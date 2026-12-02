//! Files kept outside SQLite under the coordinator's data directory.

use std::{collections::BTreeSet, io, io::Seek, path::PathBuf, sync::Arc};

use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{
        HeaderValue, StatusCode,
        header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_TYPE},
    },
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use protocol::{Artifact, BlobHash, BlobList, OutputFile, TaskId};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{
    fs::{self, File},
    io::{AsyncReadExt, AsyncWriteExt},
};
use tokio_util::io::ReaderStream;
use tracing::error;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::{jobs::safe_relative, registry::LogWrite};

#[derive(Clone)]
pub struct Files(Arc<PathBuf>);

impl Files {
    pub fn new(root: PathBuf) -> Self {
        Self(Arc::new(root))
    }

    pub fn blob_path(&self, hash: &BlobHash) -> Result<PathBuf, FileError> {
        let hash = &hash.0;
        if hash.len() != 64
            || !hash
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(FileError::BadRequest("expected a lowercase SHA-256 hash"));
        }
        let (prefix, suffix) = hash.split_at(2);
        Ok(self.0.join("blobs").join(prefix).join(suffix))
    }

    pub async fn has_blob(&self, hash: &BlobHash) -> Result<bool, FileError> {
        Ok(fs::try_exists(self.blob_path(hash)?).await?)
    }

    pub fn log_path(&self, task: TaskId) -> PathBuf {
        self.0.join("logs").join(format!("{}.log", task.0))
    }

    pub async fn write_log(&self, write: &LogWrite) -> io::Result<()> {
        match write {
            LogWrite::Reset(task) => {
                let path = self.log_path(*task);
                if fs::try_exists(&path).await? {
                    let temp =
                        tempfile::NamedTempFile::new_in(path.parent().expect("log has a parent"))?;
                    temp.persist(path).map_err(|failure| failure.error)?;
                }
                Ok(())
            }
            LogWrite::Append(task, lines) => {
                let path = self.log_path(*task);
                fs::create_dir_all(path.parent().expect("log has a parent")).await?;
                let mut log = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .await?;
                let mut text = lines.join("\n");
                text.push('\n');
                log.write_all(text.as_bytes()).await?;
                log.flush().await
            }
        }
    }

    pub async fn check_outputs(&self, outputs: &[OutputFile]) -> Result<(), String> {
        let mut paths = BTreeSet::new();
        for output in outputs {
            if !safe_relative(&output.rel_path) || !paths.insert(&output.rel_path) {
                return Err(format!(
                    "unsafe or duplicate output path {:?}",
                    output.rel_path
                ));
            }
            let path = self
                .blob_path(&output.hash)
                .map_err(|_| "invalid output blob hash")?;
            let size = fs::metadata(path)
                .await
                .map_err(|error| format!("output blob {}: {error}", output.hash.0))?
                .len();
            if size != output.size_bytes || size > i64::MAX as u64 {
                return Err(format!("output blob {} has the wrong size", output.hash.0));
            }
        }
        Ok(())
    }

    pub async fn archive(&self, artifacts: Vec<Artifact>) -> Result<File, FileError> {
        let files = self.clone();
        let file = tokio::task::spawn_blocking(move || -> Result<_, FileError> {
            let mut zip = ZipWriter::new(tempfile::tempfile_in(files.0.as_path())?);
            for artifact in artifacts {
                let mut blob = std::fs::File::open(files.blob_path(&artifact.hash)?)?;
                let options = SimpleFileOptions::default()
                    .compression_method(CompressionMethod::Stored)
                    .large_file(artifact.size_bytes > u32::MAX as u64);
                zip.start_file(artifact.rel_path, options)
                    .map_err(io::Error::other)?;
                io::copy(&mut blob, &mut zip)?;
            }
            let mut file = zip.finish().map_err(io::Error::other)?;
            file.rewind()?;
            Ok(file)
        })
        .await
        .map_err(io::Error::other)??;
        Ok(File::from_std(file))
    }

    async fn upload(&self, hash: BlobHash, body: Body) -> Result<StatusCode, FileError> {
        let path = self.blob_path(&hash)?;
        let dir = path.parent().expect("blob has a parent");
        fs::create_dir_all(dir).await?;
        let (file, temp) = tempfile::NamedTempFile::new_in(dir)?.into_parts();
        let mut file = File::from_std(file);
        let mut digest = Sha256::new();
        let mut body = body.into_data_stream();
        while let Some(bytes) = body.next().await {
            let bytes = bytes.map_err(|_| FileError::BadRequest("could not read upload body"))?;
            digest.update(&bytes);
            file.write_all(&bytes).await?;
        }
        if hex::encode(digest.finalize()) != hash.0 {
            return Err(FileError::BadRequest(
                "body does not match the SHA-256 hash",
            ));
        }
        file.sync_all().await?;
        drop(file);
        match temp.persist_noclobber(path) {
            Ok(()) => Ok(StatusCode::CREATED),
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(StatusCode::OK),
            Err(e) => Err(e.error.into()),
        }
    }
}

#[derive(Debug)]
pub enum FileError {
    BadRequest(&'static str),
    Io(io::Error),
}

impl From<io::Error> for FileError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl IntoResponse for FileError {
    fn into_response(self) -> Response {
        match self {
            Self::BadRequest(reason) => (StatusCode::BAD_REQUEST, reason).into_response(),
            Self::Io(e) if e.kind() == io::ErrorKind::NotFound => {
                StatusCode::NOT_FOUND.into_response()
            }
            Self::Io(e) => {
                error!("accessing render files: {e}");
                StatusCode::INTERNAL_SERVER_ERROR.into_response()
            }
        }
    }
}

pub async fn missing_blobs(
    State(files): State<Files>,
    Json(list): Json<BlobList>,
) -> Result<Json<BlobList>, FileError> {
    let mut hashes = Vec::new();
    for hash in list.hashes {
        if !files.has_blob(&hash).await? {
            hashes.push(hash);
        }
    }
    Ok(Json(BlobList { hashes }))
}

pub async fn put_blob(
    State(files): State<Files>,
    Path(hash): Path<BlobHash>,
    body: Body,
) -> Result<StatusCode, FileError> {
    files.upload(hash, body).await
}

#[derive(Deserialize)]
pub struct BlobQuery {
    name: Option<String>,
}

pub async fn get_blob(
    State(files): State<Files>,
    Path(hash): Path<BlobHash>,
    Query(query): Query<BlobQuery>,
) -> Result<Response, FileError> {
    let file = File::open(files.blob_path(&hash)?).await?;
    let mime = query
        .name
        .as_deref()
        .map(|name| mime_guess::from_path(name).first_or_octet_stream())
        .unwrap_or(mime_guess::mime::APPLICATION_OCTET_STREAM);
    file_response(file, mime.as_ref(), query.name.as_deref()).await
}

pub async fn file_response(
    file: File,
    mime: &str,
    name: Option<&str>,
) -> Result<Response, FileError> {
    let len = file.metadata().await?.len();
    let mut response = Body::from_stream(ReaderStream::new(file.take(len))).into_response();
    let headers = response.headers_mut();
    headers.insert(CONTENT_LENGTH, HeaderValue::from(len));
    headers.insert(CONTENT_TYPE, mime.parse().expect("valid MIME type"));
    if let Some(name) = name {
        let name = utf8_percent_encode(name, NON_ALPHANUMERIC);
        let header = format!("attachment; filename*=UTF-8''{name}");
        headers.insert(
            CONTENT_DISPOSITION,
            header.parse().expect("encoded filename"),
        );
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn uploads_verify_the_hash_and_deduplicate() {
        let root = tempfile::tempdir().unwrap();
        let files = Files::new(root.path().into());
        let bytes = b"render input";
        let hash = BlobHash(hex::encode(Sha256::digest(bytes)));

        let wrong = files.upload(hash.clone(), Body::from("wrong")).await;
        assert!(matches!(wrong, Err(FileError::BadRequest(_))));
        assert!(!files.has_blob(&hash).await.unwrap());
        let path = files.blob_path(&hash).unwrap();
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            0
        );

        let (first, second) = tokio::join!(
            files.upload(hash.clone(), Body::from(bytes.as_slice())),
            files.upload(hash.clone(), Body::from(bytes.as_slice())),
        );
        let mut statuses = [first.unwrap().as_u16(), second.unwrap().as_u16()];
        statuses.sort();
        assert_eq!(statuses, [200, 201]);
        assert_eq!(fs::read(path).await.unwrap(), bytes);
        let wrong = files.upload(hash.clone(), Body::from("wrong")).await;
        assert!(matches!(wrong, Err(FileError::BadRequest(_))));
        assert!(files.has_blob(&hash).await.unwrap());
        assert!(files.blob_path(&BlobHash("../outside".into())).is_err());
    }
}
