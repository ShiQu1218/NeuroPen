//! Shared downloader for local STT and TTS model files.
//!
//! Emits `{ modelId, status, downloadedBytes, totalBytes, progressPct }` on the event given to
//! `ModelDownload::new`, where status is start | downloading | done | cancelled | error.

use futures_util::StreamExt;
use once_cell::sync::Lazy;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::Emitter;
use tokio::io::AsyncWriteExt;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Large models may take an hour, so only a stalled connection ends a download.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

static DOWNLOAD_CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(STALL_TIMEOUT)
        .build()
        .expect("Failed to build model download client")
});

pub struct DownloadArtifact {
    pub path: PathBuf,
    pub url: String,
}

#[derive(Default)]
struct Progress {
    downloaded: u64,
    total: Option<u64>,
}

/// One download slot: a second download on the same slot is refused while one is running.
pub struct ModelDownload {
    event: &'static str,
    active: AtomicBool,
    cancel: AtomicBool,
}

struct ActiveGuard<'a>(&'a AtomicBool);

impl Drop for ActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl ModelDownload {
    pub const fn new(event: &'static str) -> Self {
        Self {
            event,
            active: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        }
    }

    /// Downloads every artifact that is not on disk yet, then runs `finish` before reporting done.
    pub async fn run(
        &self,
        app: &tauri::AppHandle,
        model_id: &str,
        artifacts: &[DownloadArtifact],
        finish: impl Future<Output = Result<(), String>>,
    ) -> Result<(), String> {
        if self.active.swap(true, Ordering::SeqCst) {
            return Err("Another model download is in progress".to_string());
        }
        let _active = ActiveGuard(&self.active);
        self.cancel.store(false, Ordering::SeqCst);

        let mut progress = Progress::default();
        let report = |status: &str, progress: &Progress| {
            let percent = match (status, progress.total) {
                ("done", _) => 100.0,
                ("downloading", Some(total)) if total > 0 => {
                    (progress.downloaded as f64 / total as f64 * 100.0).min(100.0)
                }
                _ => 0.0,
            };
            let _ = app.emit(
                self.event,
                serde_json::json!({
                    "modelId": model_id,
                    "status": status,
                    "downloadedBytes": progress.downloaded,
                    "totalBytes": progress.total,
                    "progressPct": percent,
                }),
            );
        };

        let result = async {
            for artifact in artifacts {
                if let Ok(metadata) = artifact.path.metadata() {
                    progress.downloaded += metadata.len();
                }
            }
            report("start", &progress);
            for artifact in artifacts.iter().filter(|artifact| !artifact.path.is_file()) {
                download_file(artifact, &mut progress, &self.cancel, |progress| {
                    report("downloading", progress)
                })
                .await?;
            }
            finish.await
        }
        .await;

        let status = match &result {
            Ok(()) => "done",
            Err(_) if self.cancel.load(Ordering::SeqCst) => "cancelled",
            Err(_) => "error",
        };
        report(status, &progress);
        result
    }

    /// Returns true when a running download was asked to stop.
    pub fn cancel(&self) -> bool {
        let active = self.active.load(Ordering::SeqCst);
        if active {
            self.cancel.store(true, Ordering::SeqCst);
        }
        active
    }
}

/// Downloads to a temporary sibling file so an interrupted download never looks installed.
async fn download_file(
    artifact: &DownloadArtifact,
    progress: &mut Progress,
    cancel: &AtomicBool,
    on_chunk: impl Fn(&Progress),
) -> Result<(), String> {
    if let Some(parent) = artifact.path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Failed to create model directory: {e}"))?;
    }
    let mut temp_name = artifact.path.file_name().unwrap_or_default().to_os_string();
    temp_name.push(".download");
    let temp_path = artifact.path.with_file_name(temp_name);

    let mut result = write_body(&artifact.url, &temp_path, progress, cancel, on_chunk).await;
    if result.is_ok() {
        result = tokio::fs::rename(&temp_path, &artifact.path)
            .await
            .map_err(|e| format!("Failed to finalize model file: {e}"));
    }
    if result.is_err() {
        let _ = tokio::fs::remove_file(&temp_path).await;
    }
    result
}

async fn write_body(
    url: &str,
    temp_path: &Path,
    progress: &mut Progress,
    cancel: &AtomicBool,
    on_chunk: impl Fn(&Progress),
) -> Result<(), String> {
    let response = DOWNLOAD_CLIENT
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to download model artifact: {e}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Download failed with status {status}"));
    }
    if let Some(length) = response.content_length() {
        progress.total = Some(progress.total.unwrap_or(progress.downloaded) + length);
    }

    let mut file = tokio::fs::File::create(temp_path)
        .await
        .map_err(|e| format!("Failed to create model file: {e}"))?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancel.load(Ordering::SeqCst) {
            return Err("Model download cancelled".to_string());
        }
        let bytes = chunk.map_err(|e| format!("Failed to read download chunk: {e}"))?;
        file.write_all(&bytes)
            .await
            .map_err(|e| format!("Failed to write model file: {e}"))?;
        progress.downloaded += bytes.len() as u64;
        on_chunk(progress);
    }
    file.flush()
        .await
        .map_err(|e| format!("Failed to write model file: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Serves one HTTP response that announces 10 bytes and sends `body`.
    fn serve_once(body: &'static [u8]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let _ = socket.read(&mut [0; 1024]);
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n");
            let _ = socket.write_all(body);
        });
        format!("http://{address}/model.bin")
    }

    #[tokio::test]
    async fn only_complete_downloads_are_installed() {
        let dir = std::env::temp_dir().join(format!("neuropen-download-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cancel = AtomicBool::new(false);
        let artifact = |url| DownloadArtifact {
            path: dir.join("model.bin"),
            url,
        };

        let mut progress = Progress::default();
        let cut_off = artifact(serve_once(b"12345"));
        assert!(download_file(&cut_off, &mut progress, &cancel, |_| {})
            .await
            .is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

        let mut progress = Progress::default();
        let complete = artifact(serve_once(b"1234567890"));
        download_file(&complete, &mut progress, &cancel, |_| {})
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.join("model.bin")).unwrap(), b"1234567890");
        assert_eq!((progress.downloaded, progress.total), (10, Some(10)));

        let _ = std::fs::remove_dir_all(dir);
    }
}
