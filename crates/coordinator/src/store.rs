//! SQLite persistence. A host's spec is stored as JSON of its wire type, and
//! telemetry as mergeable per-minute folds.

use std::{collections::BTreeMap, str::FromStr};

use anyhow::Context;
use protocol::{Host, HostId, HostSpec, HostStatus, TelemetryRollup, UnixMs, UserLogin};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};

use crate::{
    registry::Write,
    rollup::{GpuFold, MinuteFold},
};

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    pub async fn open(path: &str) -> anyhow::Result<Self> {
        let options = SqliteConnectOptions::from_str(path)?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePool::connect_with(options)
            .await
            .with_context(|| format!("opening {path}"))?;
        sqlx::migrate!().run(&pool).await?;
        Ok(Store { pool })
    }

    /// Every stored host. Status is not stored, so these come back offline.
    pub async fn hosts(&self) -> anyhow::Result<Vec<Host>> {
        let rows = sqlx::query("SELECT id, owner, spec, last_seen FROM hosts")
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|row| {
                let spec: HostSpec = serde_json::from_str(row.get("spec"))?;
                Ok(Host {
                    id: HostId(row.get::<String, _>("id").parse()?),
                    owner: UserLogin(row.get("owner")),
                    spec,
                    status: HostStatus::Offline,
                    last_seen: row.get("last_seen"),
                })
            })
            .collect()
    }

    pub async fn host_exists(&self, id: HostId) -> anyhow::Result<bool> {
        let row = sqlx::query("SELECT 1 FROM hosts WHERE id = ?")
            .bind(id.0.to_string())
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.is_some())
    }

    pub async fn apply(&self, write: &Write) -> anyhow::Result<()> {
        match write {
            Write::Host(host) => {
                // A host's owner never changes, so a row with another owner is left alone.
                let done = sqlx::query(
                    "INSERT INTO hosts (id, owner, spec, last_seen) VALUES (?, ?, ?, ?)
                     ON CONFLICT (id) DO UPDATE SET spec = excluded.spec, last_seen = excluded.last_seen
                     WHERE hosts.owner = excluded.owner",
                )
                .bind(host.id.0.to_string())
                .bind(&host.owner.0)
                .bind(serde_json::to_string(&host.spec)?)
                .bind(host.last_seen)
                .execute(&self.pool)
                .await?;
                anyhow::ensure!(
                    done.rows_affected() == 1,
                    "host {} is stored with another owner",
                    host.id.0
                );
            }
            Write::Rollup(id, fold) => self.merge_fold(*id, fold).await?,
        }
        Ok(())
    }

    /// Adds `fold` to whatever is already stored for its minute.
    async fn merge_fold(&self, id: HostId, fold: &MinuteFold) -> anyhow::Result<()> {
        let id = id.0.to_string();
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO minute_folds (host_id, minute, samples, cpu_sum, ram_max) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT (host_id, minute) DO UPDATE SET
                samples = samples + excluded.samples,
                cpu_sum = cpu_sum + excluded.cpu_sum,
                ram_max = max(ram_max, excluded.ram_max)",
        )
        .bind(&id)
        .bind(fold.minute)
        .bind(fold.samples)
        .bind(fold.cpu_sum)
        .bind(fold.ram_max as i64)
        .execute(&mut *tx)
        .await?;
        for (index, gpu) in &fold.gpus {
            sqlx::query(
                "INSERT INTO gpu_minute_folds
                    (host_id, minute, gpu_index, samples, util_sum, vram_max, temp_max, power_sum, power_samples)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT (host_id, minute, gpu_index) DO UPDATE SET
                    samples = samples + excluded.samples,
                    util_sum = util_sum + excluded.util_sum,
                    vram_max = max(vram_max, excluded.vram_max),
                    temp_max = max(temp_max, excluded.temp_max),
                    power_sum = power_sum + excluded.power_sum,
                    power_samples = power_samples + excluded.power_samples",
            )
            .bind(&id)
            .bind(fold.minute)
            .bind(index)
            .bind(gpu.samples)
            .bind(gpu.util_sum)
            .bind(gpu.vram_max as i64)
            .bind(gpu.temp_max)
            .bind(gpu.power_sum)
            .bind(gpu.power_samples)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Rollups for `id` with `minute >= since`, oldest first.
    pub async fn history(&self, id: HostId, since: UnixMs) -> anyhow::Result<Vec<TelemetryRollup>> {
        let id = id.0.to_string();
        // One read transaction, so a flush that commits between the two
        // queries cannot mix CPU and GPU rows from different moments.
        let mut tx = self.pool.begin().await?;
        let minutes = sqlx::query(
            "SELECT minute, samples, cpu_sum, ram_max FROM minute_folds
             WHERE host_id = ? AND minute >= ? ORDER BY minute",
        )
        .bind(&id)
        .bind(since)
        .fetch_all(&mut *tx)
        .await?;
        let mut folds: BTreeMap<UnixMs, MinuteFold> = minutes
            .iter()
            .map(|row| {
                let minute = row.get("minute");
                let fold = MinuteFold {
                    minute,
                    samples: row.get("samples"),
                    cpu_sum: row.get("cpu_sum"),
                    ram_max: row.get::<i64, _>("ram_max") as u64,
                    gpus: BTreeMap::new(),
                };
                (minute, fold)
            })
            .collect();
        let gpus = sqlx::query(
            "SELECT minute, gpu_index, samples, util_sum, vram_max, temp_max, power_sum, power_samples
             FROM gpu_minute_folds WHERE host_id = ? AND minute >= ?",
        )
        .bind(&id)
        .bind(since)
        .fetch_all(&mut *tx)
        .await?;
        for row in &gpus {
            let Some(fold) = folds.get_mut(&row.get("minute")) else {
                continue;
            };
            let gpu = GpuFold {
                samples: row.get("samples"),
                util_sum: row.get("util_sum"),
                vram_max: row.get::<i64, _>("vram_max") as u64,
                temp_max: row.get("temp_max"),
                power_sum: row.get("power_sum"),
                power_samples: row.get("power_samples"),
            };
            fold.gpus.insert(row.get("gpu_index"), gpu);
        }
        Ok(folds.into_values().map(MinuteFold::close).collect())
    }

    pub async fn prune_rollups(&self, before: UnixMs) -> anyhow::Result<u64> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM gpu_minute_folds WHERE minute < ?")
            .bind(before)
            .execute(&mut *tx)
            .await?;
        let done = sqlx::query("DELETE FROM minute_folds WHERE minute < ?")
            .bind(before)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(done.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use protocol::{CpuSpec, GpuRollup};
    use uuid::Uuid;

    use super::*;
    use crate::rollup::tests::{gpu, sample};

    fn host(id: HostId, hostname: &str, last_seen: UnixMs) -> Host {
        Host {
            id,
            owner: UserLogin("alice@github".into()),
            spec: HostSpec {
                hostname: hostname.into(),
                os: "Linux".into(),
                kernel: "6".into(),
                agent_version: "0.1.0".into(),
                cpu: CpuSpec {
                    model: "cpu".into(),
                    physical_cores: 8,
                    threads: 16,
                    max_mhz: 5000,
                },
                ram_bytes: 64,
                disks: vec![],
                gpus: vec![],
                engines: vec![],
            },
            status: HostStatus::Idle,
            last_seen,
        }
    }

    #[tokio::test]
    async fn hosts_and_rollups_round_trip_and_prune() {
        let store = Store::open("sqlite::memory:").await.unwrap();
        let id = HostId(Uuid::from_u128(1));
        assert!(!store.host_exists(id).await.unwrap());

        store
            .apply(&Write::Host(host(id, "box-a", 1_000)))
            .await
            .unwrap();
        store
            .apply(&Write::Host(host(id, "box-b", 2_000)))
            .await
            .unwrap();
        assert!(store.host_exists(id).await.unwrap());

        let loaded = store.hosts().await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].spec.hostname, "box-b");
        assert_eq!(loaded[0].status, HostStatus::Offline);
        assert_eq!(loaded[0].last_seen, 2_000);

        let r1 = MinuteFold::new(&sample(
            60_000,
            12.5,
            100,
            vec![gpu(0, 50.0, 1024, 60.0, Some(180.0))],
        ));
        let r2 = MinuteFold::new(&sample(120_000, 25.0, 200, vec![]));
        store.apply(&Write::Rollup(id, r1.clone())).await.unwrap();
        store.apply(&Write::Rollup(id, r2.clone())).await.unwrap();
        let (r1, r2) = (r1.close(), r2.close());

        assert_eq!(
            store.history(id, 60_000).await.unwrap(),
            vec![r1, r2.clone()]
        );
        assert_eq!(store.history(id, 120_000).await.unwrap(), vec![r2.clone()]);

        assert_eq!(store.prune_rollups(120_000).await.unwrap(), 1);
        assert_eq!(store.history(id, 0).await.unwrap(), vec![r2]);
    }

    #[tokio::test]
    async fn flushes_of_the_same_minute_merge() {
        let store = Store::open("sqlite::memory:").await.unwrap();
        let id = HostId(Uuid::from_u128(1));
        store.apply(&Write::Host(host(id, "box", 0))).await.unwrap();
        let mut first = MinuteFold::new(&sample(
            60_000,
            80.0,
            100,
            vec![gpu(0, 90.0, 8, 70.0, Some(300.0))],
        ));
        first.push(&sample(61_000, 50.0, 40, vec![gpu(0, 30.0, 4, 50.0, None)]));
        let second = MinuteFold::new(&sample(
            62_000,
            20.0,
            10,
            vec![gpu(0, 60.0, 2, 40.0, Some(100.0))],
        ));

        store.apply(&Write::Rollup(id, first)).await.unwrap();
        store.apply(&Write::Rollup(id, second)).await.unwrap();

        assert_eq!(
            store.history(id, 0).await.unwrap(),
            vec![TelemetryRollup {
                minute: 60_000,
                cpu_util_avg: 50.0,
                ram_used_max: 100,
                gpus: vec![GpuRollup {
                    index: 0,
                    util_avg: 60.0,
                    vram_used_max: 8,
                    temp_max: 70.0,
                    power_avg: Some(200.0),
                }],
            }]
        );
    }

    #[tokio::test]
    async fn rollups_stored_before_folds_are_served_unchanged() {
        let path =
            std::env::temp_dir().join(format!("hosting-gpu-migrate-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let url = format!("sqlite://{}?mode=rwc", path.display());
        let id = HostId(Uuid::from_u128(1));
        let old = TelemetryRollup {
            minute: 60_000,
            cpu_util_avg: 12.5,
            ram_used_max: 100,
            gpus: vec![GpuRollup {
                index: 0,
                util_avg: 50.0,
                vram_used_max: 1024,
                temp_max: 60.0,
                power_avg: None,
            }],
        };
        {
            let pool = SqlitePool::connect(&url).await.unwrap();
            let mut first = sqlx::migrate!();
            first.migrations = first.migrations[..1].to_vec().into();
            first.run(&pool).await.unwrap();
            sqlx::query("INSERT INTO hosts VALUES (?, 'alice@github', '{}', 0)")
                .bind(id.0.to_string())
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO telemetry_rollups VALUES (?, ?, ?)")
                .bind(id.0.to_string())
                .bind(old.minute)
                .bind(serde_json::to_string(&old).unwrap())
                .execute(&pool)
                .await
                .unwrap();
            pool.close().await;
        }

        let store = Store::open(&url).await.unwrap();

        assert_eq!(store.history(id, 0).await.unwrap(), vec![old]);
    }
}
