//! SQLite persistence. Hosts and rollups are stored as JSON of their wire types.

use std::str::FromStr;

use anyhow::Context;
use protocol::{Host, HostId, HostSpec, HostStatus, TelemetryRollup, UnixMs, UserLogin};
use sqlx::{
    Row, SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode},
};

use crate::registry::Write;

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
            Write::Rollup(id, rollup) => {
                sqlx::query("INSERT OR REPLACE INTO telemetry_rollups (host_id, minute, rollup) VALUES (?, ?, ?)")
                    .bind(id.0.to_string())
                    .bind(rollup.minute)
                    .bind(serde_json::to_string(rollup)?)
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(())
    }

    /// Rollups for `id` with `minute >= since`, oldest first.
    pub async fn history(&self, id: HostId, since: UnixMs) -> anyhow::Result<Vec<TelemetryRollup>> {
        let rows = sqlx::query("SELECT rollup FROM telemetry_rollups WHERE host_id = ? AND minute >= ? ORDER BY minute")
            .bind(id.0.to_string())
            .bind(since)
            .fetch_all(&self.pool)
            .await?;
        rows.iter()
            .map(|row| Ok(serde_json::from_str(row.get("rollup"))?))
            .collect()
    }

    pub async fn prune_rollups(&self, before: UnixMs) -> anyhow::Result<u64> {
        let done = sqlx::query("DELETE FROM telemetry_rollups WHERE minute < ?")
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(done.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use protocol::{CpuSpec, GpuRollup};
    use uuid::Uuid;

    use super::*;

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

        let r1 = TelemetryRollup {
            minute: 60_000,
            cpu_util_avg: 12.5,
            ram_used_max: 100,
            gpus: vec![GpuRollup {
                index: 0,
                util_avg: 50.0,
                vram_used_max: 1024,
                temp_max: 60.0,
                power_avg: Some(180.0),
            }],
        };
        let r2 = TelemetryRollup {
            minute: 120_000,
            cpu_util_avg: 25.0,
            ram_used_max: 200,
            gpus: vec![],
        };
        store.apply(&Write::Rollup(id, r1.clone())).await.unwrap();
        store.apply(&Write::Rollup(id, r2.clone())).await.unwrap();

        assert_eq!(
            store.history(id, 60_000).await.unwrap(),
            vec![r1, r2.clone()]
        );
        assert_eq!(store.history(id, 120_000).await.unwrap(), vec![r2.clone()]);

        assert_eq!(store.prune_rollups(120_000).await.unwrap(), 1);
        assert_eq!(store.history(id, 0).await.unwrap(), vec![r2]);
    }
}
