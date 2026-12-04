//! Content-addressed blob cache and HTTP client for the coordinator's blob routes.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::Context;
use futures_util::StreamExt;
use protocol::{BlobHash, BlobList};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
use uuid::Uuid;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HASH_BUF_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub struct BlobStore {
    client: reqwest::Client,
    base_url: String,
    cache_dir: PathBuf,
    /// One lock per blob being fetched, so tasks sharing a host download each blob once.
    fetching: FetchLocks,
}

type FetchLocks = Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>;

/// A task's hold on one blob's fetch lock. Dropping it, even when the fetch is
/// cancelled, removes the map entry once no other task holds or waits on it.
struct FetchClaim {
    map: FetchLocks,
    hash: String,
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl FetchClaim {
    fn new(map: &FetchLocks, hash: &str) -> Self {
        let lock = map
            .lock()
            .expect("blob fetch map poisoned")
            .entry(hash.to_owned())
            .or_default()
            .clone();
        Self {
            map: map.clone(),
            hash: hash.to_owned(),
            lock,
        }
    }
}

impl Drop for FetchClaim {
    fn drop(&mut self) {
        let mut map = self.map.lock().expect("blob fetch map poisoned");
        // Claims clone the lock under this map lock, so two holders (map and us) means none wait.
        if Arc::strong_count(&self.lock) == 2 {
            map.remove(&self.hash);
        }
    }
}

impl BlobStore {
    pub fn new(coordinator_ws_url: &str, cache_dir: PathBuf) -> anyhow::Result<Self> {
        let base_url = coordinator_http_base(coordinator_ws_url)?;
        let client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            client,
            base_url,
            cache_dir,
            fetching: Arc::default(),
        })
    }

    pub fn default_cache_dir() -> anyhow::Result<PathBuf> {
        crate::state::user_dir(
            ".cache/hosting-gpu-agent",
            r"hosting-gpu\cache",
            "--cache-dir",
        )
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn blob_path(&self, hash: &BlobHash) -> anyhow::Result<PathBuf> {
        validate_hash(&hash.0)?;
        Ok(self
            .cache_dir
            .join("blobs")
            .join(&hash.0[..2])
            .join(&hash.0[2..]))
    }

    /// Returns the local path to `hash`, downloading and verifying it if absent.
    pub async fn ensure_blob(&self, hash: &BlobHash) -> anyhow::Result<PathBuf> {
        let target = self.blob_path(hash)?;
        if tokio::fs::try_exists(&target)
            .await
            .with_context(|| format!("checking {}", target.display()))?
        {
            return Ok(target);
        }

        let claim = FetchClaim::new(&self.fetching, &hash.0);
        let _fetching = claim.lock.lock().await;
        if tokio::fs::try_exists(&target)
            .await
            .with_context(|| format!("checking {}", target.display()))?
        {
            return Ok(target);
        }
        self.download(hash, &target).await
    }

    async fn download(&self, hash: &BlobHash, target: &Path) -> anyhow::Result<PathBuf> {
        let target = target.to_path_buf();
        let parent = target.parent().context("blob path has no parent")?;
        tokio::fs::create_dir_all(parent)
            .await
            .with_context(|| format!("creating {}", parent.display()))?;

        let url = format!("{}/api/blobs/{}", self.base_url, hash.0);
        let response = self
            .client
            .get(&url)
            .send()
            .await
            .with_context(|| format!("downloading blob {}", hash.0))?;
        if !response.status().is_success() {
            anyhow::bail!(
                "GET {} failed with status {}",
                url,
                response.status().as_u16()
            );
        }

        let tmp = parent.join(format!(".tmp.{}", Uuid::new_v4()));
        let mut guard = TempFileGuard::new(tmp.clone());
        let mut file = tokio::fs::File::create(&tmp)
            .await
            .with_context(|| format!("creating {}", tmp.display()))?;
        let mut hasher = Sha256::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.with_context(|| format!("reading blob {}", hash.0))?;
            hasher.update(&chunk);
            file.write_all(&chunk)
                .await
                .with_context(|| format!("writing {}", tmp.display()))?;
        }
        file.flush()
            .await
            .with_context(|| format!("flushing {}", tmp.display()))?;
        drop(file);

        let actual = hex::encode(hasher.finalize());
        if actual != hash.0 {
            anyhow::bail!("blob {} hash mismatch: got {}", hash.0, actual);
        }

        if let Err(err) = tokio::fs::rename(&tmp, &target).await {
            // Another agent process may have placed the same verified blob first.
            if !tokio::fs::try_exists(&target).await.unwrap_or(false) {
                return Err(err).with_context(|| {
                    format!("renaming {} to {}", tmp.display(), target.display())
                });
            }
            return Ok(target);
        }
        guard.defuse();
        Ok(target)
    }

    /// Queries `/api/blobs/missing` and uploads every blob the coordinator lacks.
    pub async fn upload_missing(&self, files: &[(BlobHash, PathBuf)]) -> anyhow::Result<()> {
        let mut by_hash: HashMap<&str, &Path> = HashMap::new();
        let mut unique_hashes = Vec::new();
        for (hash, path) in files {
            validate_hash(&hash.0)?;
            if by_hash.insert(hash.0.as_str(), path.as_path()).is_none() {
                unique_hashes.push(hash.clone());
            }
        }
        if unique_hashes.is_empty() {
            return Ok(());
        }

        let missing_url = format!("{}/api/blobs/missing", self.base_url);
        let response = self
            .client
            .post(&missing_url)
            .json(&BlobList {
                hashes: unique_hashes,
            })
            .send()
            .await
            .context("querying missing blobs")?;
        if !response.status().is_success() {
            anyhow::bail!(
                "POST {} failed with status {}",
                missing_url,
                response.status().as_u16()
            );
        }
        let missing: BlobList = response
            .json()
            .await
            .context("parsing missing blobs response")?;

        let mut uploaded = HashSet::new();
        for hash in missing.hashes {
            if !uploaded.insert(hash.0.clone()) {
                continue;
            }
            let Some(&path) = by_hash.get(hash.0.as_str()) else {
                anyhow::bail!("coordinator requested unknown blob {}", hash.0);
            };
            let file = tokio::fs::File::open(path)
                .await
                .with_context(|| format!("opening {} for upload", path.display()))?;
            let put_url = format!("{}/api/blobs/{}", self.base_url, hash.0);
            let put_resp = self
                .client
                .put(&put_url)
                .body(reqwest::Body::from(file))
                .send()
                .await
                .with_context(|| format!("uploading blob {}", hash.0))?;
            if !put_resp.status().is_success() {
                anyhow::bail!(
                    "PUT {} failed with status {}",
                    put_url,
                    put_resp.status().as_u16()
                );
            }
        }
        Ok(())
    }
}

/// Derives the coordinator HTTP base URL from its WebSocket URL.
/// `ws://host:port/api/agent` becomes `http://host:port`.
pub fn coordinator_http_base(ws_url: &str) -> anyhow::Result<String> {
    let mut url = Url::parse(ws_url).with_context(|| format!("invalid coordinator URL {ws_url:?}"))?;
    let scheme = match url.scheme() {
        "ws" => "http",
        "wss" => "https",
        other => anyhow::bail!("expected ws:// or wss:// coordinator URL, got {other:?}"),
    };
    if url.host_str().is_none() {
        anyhow::bail!("coordinator URL {ws_url:?} has no host");
    }
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("failed to set scheme {scheme}"))?;
    let prefix = url
        .path()
        .strip_suffix("/api/agent")
        .or_else(|| url.path().strip_suffix("/api/agent/"))
        .unwrap_or("")
        .to_string();
    url.set_path(&prefix);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url.as_str().trim_end_matches('/').to_string())
}

pub fn validate_hash(hash: &str) -> anyhow::Result<()> {
    if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        anyhow::bail!("invalid sha256 blob hash {hash:?}");
    }
    Ok(())
}

/// Computes the lowercase hex SHA-256 and byte length of `path`.
pub async fn hash_file(path: &Path) -> anyhow::Result<(BlobHash, u64)> {
    let mut file = tokio::fs::File::open(path)
        .await
        .with_context(|| format!("opening {} to hash", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; HASH_BUF_BYTES];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .await
            .with_context(|| format!("reading {} to hash", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((BlobHash(hex::encode(hasher.finalize())), total))
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn defuse(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use axum::{
        Json, Router,
        body::Bytes,
        extract::{Path as AxumPath, State},
        http::StatusCode,
        routing::{get, post},
    };
    use tokio::sync::Mutex;

    use super::*;

    fn sha256(data: &[u8]) -> BlobHash {
        BlobHash(hex::encode(Sha256::digest(data)))
    }

    #[test]
    fn derives_http_base_url_from_websocket_url() {
        assert_eq!(
            coordinator_http_base("ws://127.0.0.1:7420/api/agent").unwrap(),
            "http://127.0.0.1:7420"
        );
        assert_eq!(
            coordinator_http_base("wss://farm.example.com/api/agent").unwrap(),
            "https://farm.example.com"
        );
        assert_eq!(
            coordinator_http_base("ws://host:8080/sub/api/agent?x=1").unwrap(),
            "http://host:8080/sub"
        );
        assert!(coordinator_http_base("http://127.0.0.1:7420/api/agent").is_err());
    }

    #[test]
    fn validates_sha256_hashes() {
        let valid = sha256(b"hello");
        assert!(validate_hash(&valid.0).is_ok());
        assert!(validate_hash(&valid.0.to_uppercase()).is_err());
        assert!(validate_hash("abcd").is_err());
        assert!(validate_hash(&format!("../{}", &valid.0[3..])).is_err());
    }

    #[derive(Default)]
    struct MockBlobs {
        blobs: Mutex<HashMap<String, Vec<u8>>>,
        get_count: AtomicUsize,
        put_count: AtomicUsize,
    }

    async fn start_mock_blob_server(state: Arc<MockBlobs>) -> String {
        let app = Router::new()
            .route(
                "/api/blobs/missing",
                post(
                    |State(state): State<Arc<MockBlobs>>, Json(list): Json<BlobList>| async move {
                        let blobs = state.blobs.lock().await;
                        let missing = list
                            .hashes
                            .into_iter()
                            .filter(|h| !blobs.contains_key(&h.0))
                            .collect();
                        Json(BlobList { hashes: missing })
                    },
                ),
            )
            .route(
                "/api/blobs/{hash}",
                get(
                    |State(state): State<Arc<MockBlobs>>, AxumPath(hash): AxumPath<String>| async move {
                        state.get_count.fetch_add(1, Ordering::SeqCst);
                        let blobs = state.blobs.lock().await;
                        match blobs.get(&hash) {
                            Some(bytes) => (StatusCode::OK, bytes.clone()),
                            None => (StatusCode::NOT_FOUND, Vec::new()),
                        }
                    },
                )
                .put(
                    |State(state): State<Arc<MockBlobs>>,
                     AxumPath(hash): AxumPath<String>,
                     body: Bytes| async move {
                        state.put_count.fetch_add(1, Ordering::SeqCst);
                        if sha256(&body).0 != hash {
                            return StatusCode::BAD_REQUEST;
                        }
                        let mut blobs = state.blobs.lock().await;
                        if let std::collections::hash_map::Entry::Vacant(e) = blobs.entry(hash) {
                            e.insert(body.to_vec());
                            StatusCode::CREATED
                        } else {
                            StatusCode::OK
                        }
                    },
                ),
            )
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("ws://{addr}/api/agent")
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hosting-gpu-blobs-{name}-{}",
            Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn concurrent_tasks_download_a_blob_once() {
        let server = Arc::new(MockBlobs::default());
        let data = vec![7u8; 4 * 1024 * 1024];
        let hash = sha256(&data);
        server.blobs.lock().await.insert(hash.0.clone(), data.clone());
        let ws_url = start_mock_blob_server(server.clone()).await;
        let store = BlobStore::new(&ws_url, temp_dir("concurrent")).unwrap();

        let paths = futures_util::future::join_all((0..4).map(|_| {
            let store = store.clone();
            let hash = hash.clone();
            async move { store.ensure_blob(&hash).await.unwrap() }
        }))
        .await;

        assert_eq!(server.get_count.load(Ordering::SeqCst), 1);
        assert!(paths.iter().all(|path| std::fs::read(path).unwrap() == data));
        assert!(store.fetching.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cancelled_fetch_leaves_no_lock_behind() {
        let server = Arc::new(MockBlobs::default());
        let hash = sha256(b"project bytes");
        let ws_url = start_mock_blob_server(server).await;
        let store = BlobStore::new(&ws_url, temp_dir("cancelled")).unwrap();

        let holder = FetchClaim::new(&store.fetching, &hash.0);
        let held = holder.lock.lock().await;
        // The task waits behind the holder, then is cancelled.
        let waiting = tokio::time::timeout(Duration::from_millis(50), store.ensure_blob(&hash)).await;
        assert!(waiting.is_err());
        drop(held);
        drop(holder);

        assert!(store.fetching.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn downloads_verifies_caches_and_uploads_only_missing_blobs() {
        let server = Arc::new(MockBlobs::default());
        let data = b"blender scene bytes".to_vec();
        let hash = sha256(&data);
        server.blobs.lock().await.insert(hash.0.clone(), data.clone());
        let bad_hash = sha256(b"expected bytes");
        server
            .blobs
            .lock()
            .await
            .insert(bad_hash.0.clone(), b"corrupted bytes".to_vec());

        let ws_url = start_mock_blob_server(server.clone()).await;
        let cache = temp_dir("cache");
        let store = BlobStore::new(&ws_url, cache.clone()).unwrap();

        let cached = store.ensure_blob(&hash).await.unwrap();
        assert_eq!(std::fs::read(&cached).unwrap(), data);
        assert_eq!(server.get_count.load(Ordering::SeqCst), 1);

        // Second fetch hits the local cache without another HTTP request.
        let cached_again = store.ensure_blob(&hash).await.unwrap();
        assert_eq!(cached_again, cached);
        assert_eq!(server.get_count.load(Ordering::SeqCst), 1);

        // Corrupt bytes fail hash verification and leave no file or temp file behind.
        assert!(store.ensure_blob(&bad_hash).await.is_err());
        let bad_path = store.blob_path(&bad_hash).unwrap();
        assert!(!bad_path.exists());
        let leftover: Vec<_> = std::fs::read_dir(bad_path.parent().unwrap())
            .unwrap()
            .collect();
        assert!(leftover.is_empty(), "temp file left behind");

        // Uploading one existing and one new blob only PUTs the new one.
        let out_new = cache.join("frame_00001.png");
        let new_bytes = b"rendered png bytes";
        std::fs::write(&out_new, new_bytes).unwrap();
        let (new_hash, new_size) = hash_file(&out_new).await.unwrap();
        assert_eq!(new_size, new_bytes.len() as u64);

        store
            .upload_missing(&[(hash.clone(), cached), (new_hash.clone(), out_new)])
            .await
            .unwrap();
        assert_eq!(server.put_count.load(Ordering::SeqCst), 1);
        assert_eq!(
            server.blobs.lock().await.get(&new_hash.0).unwrap(),
            new_bytes
        );

        let _ = std::fs::remove_dir_all(&cache);
    }
}
