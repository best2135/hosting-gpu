//! Files kept outside SQLite under the coordinator's data directory.

use std::{
    collections::BTreeSet,
    io,
    io::Seek,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};

use anyhow::{Context, bail};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{
        HeaderValue, StatusCode,
        header::{CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE},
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
    process::Command,
};
use tokio_util::io::ReaderStream;
use tracing::error;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::{jobs::safe_relative, registry::LogWrite};

#[derive(Clone)]
pub struct Files(Arc<PathBuf>);

const VIDEO_NAME: &str = "output.mp4";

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
            std::fs::create_dir_all(files.0.as_path())?;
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

    pub async fn encode_video(
        &self,
        artifacts: Vec<Artifact>,
        fps: u32,
        crf: u8,
    ) -> anyhow::Result<Artifact> {
        if artifacts
            .iter()
            .any(|artifact| artifact.rel_path == VIDEO_NAME)
        {
            bail!("{VIDEO_NAME} is already a job output");
        }
        let mut frames: Vec<_> = artifacts
            .into_iter()
            .filter_map(|artifact| {
                Some((
                    artifact.frame?,
                    image_extension(&artifact.rel_path)?,
                    artifact,
                ))
            })
            .collect();
        frames.sort_by(|a, b| (a.0, &a.2.rel_path).cmp(&(b.0, &b.2.rel_path)));
        let Some((_, extension, first)) = frames.first() else {
            bail!("no PNG or JPEG frames");
        };
        let task_id = first.task_id;
        let extension = if frames.iter().all(|(_, ext, _)| ext == extension) {
            *extension
        } else {
            "png"
        };

        // Numbered names keep artifact paths out of ffmpeg's arguments and
        // let the image demuxer read exactly one frame per file at the chosen fps.
        let work = tempfile::tempdir_in(self.0.as_path())?;
        for (index, (_, source_extension, artifact)) in frames.iter().enumerate() {
            let source = self
                .blob_path(&artifact.hash)
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
            let frame = format!("frame-{index:06}.{extension}");
            if *source_extension == extension {
                fs::hard_link(source, work.path().join(&frame)).await?;
            } else {
                let input = work.path().join("input.jpg");
                fs::hard_link(source, &input).await?;
                ffmpeg(work.path(), &["-i", "input.jpg", "-frames:v", "1", &frame]).await?;
                fs::remove_file(input).await?;
            }
        }
        let pattern = format!("frame-%06d.{extension}");
        let fps_arg = fps.to_string();
        let crf_arg = crf.to_string();
        ffmpeg(
            work.path(),
            &[
                "-framerate",
                &fps_arg,
                "-start_number",
                "0",
                "-i",
                &pattern,
                "-vf",
                "pad=ceil(iw/2)*2:ceil(ih/2)*2",
                "-c:v",
                "libx264",
                "-crf",
                &crf_arg,
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
                VIDEO_NAME,
            ],
        )
        .await?;

        let video = work.path().join(VIDEO_NAME);
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&video)
            .await?;
        let size_bytes = file.metadata().await?.len();
        let mut digest = Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        loop {
            let len = file.read(&mut buffer).await?;
            if len == 0 {
                break;
            }
            digest.update(&buffer[..len]);
        }
        file.sync_all().await?;
        let hash = BlobHash(hex::encode(digest.finalize()));
        let destination = self.blob_path(&hash).expect("computed SHA-256 hash");
        fs::create_dir_all(destination.parent().expect("blob has a parent")).await?;
        match fs::hard_link(video, destination).await {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        Ok(Artifact {
            task_id,
            rel_path: VIDEO_NAME.into(),
            frame: None,
            hash,
            size_bytes,
        })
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

fn image_extension(path: &str) -> Option<&'static str> {
    let ext = FsPath::new(path).extension()?.to_str()?;
    if ext.eq_ignore_ascii_case("png") {
        Some("png")
    } else if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") {
        Some("jpg")
    } else {
        None
    }
}

async fn ffmpeg(work: &FsPath, args: &[&str]) -> anyhow::Result<()> {
    let result = Command::new("ffmpeg")
        .current_dir(work)
        .args(["-y", "-nostdin", "-loglevel", "error", "-xerror"])
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .context("running ffmpeg")?;
    if !result.status.success() {
        bail!(
            "ffmpeg exited with {}: {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        );
    }
    Ok(())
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
    inline: Option<String>,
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
    let inline = matches!(query.inline.as_deref(), Some("1" | "true"));
    let name = if inline { None } else { query.name.as_deref() };
    let mut response = file_response(file, mime.as_ref(), name).await?;
    if inline {
        // A caller can name an uploaded blob as HTML or SVG.
        response
            .headers_mut()
            .insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
    }
    Ok(response)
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
    async fn inline_blob_query_keeps_content_type_and_omits_attachment() {
        let temp = tempfile::tempdir().unwrap();
        let files = Files::new(temp.path().into());
        let hash = BlobHash(hex::encode(Sha256::digest(b"blob")));
        files
            .upload(hash.clone(), Body::from("blob"))
            .await
            .unwrap();

        for (suffix, attachment) in [
            ("", true),
            ("&inline=1", false),
            ("&inline=true", false),
            ("&inline=false", true),
        ] {
            let uri = format!("/blob?name=output.mp4{suffix}").parse().unwrap();
            let response = get_blob(
                State(files.clone()),
                Path(hash.clone()),
                Query::try_from_uri(&uri).unwrap(),
            )
            .await
            .unwrap();
            assert_eq!(response.headers()[CONTENT_TYPE], "video/mp4");
            assert_eq!(
                response.headers().contains_key(CONTENT_DISPOSITION),
                attachment
            );
            assert_eq!(
                response.headers().contains_key(CONTENT_SECURITY_POLICY),
                !attachment
            );
        }
    }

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
