//! Transcribes an existing audio or video file with the configured speech engine.
//!
//! The job state lives here rather than in the webview, so it survives UI navigation and the
//! transcript is saved without the webview naming a path or supplying the content.

use crate::audio_capture::{is_effective_silence, TARGET_SAMPLE_RATE};
use crate::stt::{self, SttConfig, SttEngine};
use serde::Serialize;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::Emitter;

mod decoder;

const CHANGED_EVENT: &str = "file-transcription://changed";
/// Short enough to read as one subtitle cue, long enough to keep most of a sentence together.
/// Engines return no timestamps, so the segment is also the timing resolution.
const SEGMENT_SECONDS: (usize, usize) = (4, 9);
const RATE: usize = TARGET_SAMPLE_RATE as usize;
const FRAME_SAMPLES: usize = RATE / 10;
/// A longer gap in the file's timestamps is jumped over instead of being buffered as silence.
const MAX_GAP_SAMPLES: usize = 60 * RATE;
const CLOUD_RETRIES: u32 = 3;
/// Doubles on every retry.
const RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    #[default]
    Idle,
    Running,
    Done,
    Cancelled,
    Failed,
}

/// `code` selects the translated message in the UI; `detail` is the underlying error.
#[derive(Debug, Clone, Serialize)]
pub struct JobError {
    pub code: &'static str,
    pub detail: String,
}

impl JobError {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: Status,
    pub file_name: String,
    pub processed_seconds: f64,
    /// Zero when the file does not declare a duration.
    pub total_seconds: f64,
    /// One line per cue.
    pub text: String,
    pub error: Option<JobError>,
}

#[derive(Debug, Clone, PartialEq)]
struct Cue {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

struct Job {
    snapshot: Snapshot,
    cues: Vec<Cue>,
}

static JOB: Mutex<Job> = Mutex::new(Job {
    snapshot: Snapshot {
        status: Status::Idle,
        file_name: String::new(),
        processed_seconds: 0.0,
        total_seconds: 0.0,
        text: String::new(),
        error: None,
    },
    cues: Vec::new(),
});
/// Held from the moment the file picker opens until the job ends.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);

struct ActiveGuard;

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        ACTIVE.store(false, Ordering::SeqCst);
    }
}

fn job() -> MutexGuard<'static, Job> {
    JOB.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn snapshot() -> Snapshot {
    job().snapshot.clone()
}

pub fn cancel() {
    CANCEL.store(true, Ordering::SeqCst);
}

fn publish(app: &tauri::AppHandle, change: impl FnOnce(&mut Job)) {
    let snapshot = {
        let mut job = job();
        change(&mut job);
        job.snapshot.clone()
    };
    let _ = app.emit(CHANGED_EVENT, snapshot);
}

/// Fails before the user picks a file when the engine cannot possibly run.
fn check_engine(config: &SttConfig, allow_cloud: bool) -> Result<(), JobError> {
    if config.engine != SttEngine::OpenAi {
        return stt::validate_model_path(&config.model_path)
            .map(drop)
            .map_err(|e| JobError::new("missingModel", e));
    }
    if !allow_cloud {
        return Err(JobError::new("engineChanged", ""));
    }
    stt::get_stt_api_key()
        .map(drop)
        .map_err(|e| JobError::new("missingKey", e))
}

/// Lets the user pick a file and starts transcribing it in the background. `allow_cloud` says that
/// the UI has told the user the audio will be uploaded.
pub async fn start(
    app: tauri::AppHandle,
    config: Option<SttConfig>,
    allow_cloud: bool,
) -> Result<(), JobError> {
    if ACTIVE.swap(true, Ordering::SeqCst) {
        return Err(JobError::new("busy", ""));
    }
    let guard = ActiveGuard;
    let config = config.ok_or_else(|| JobError::new("noEngine", ""))?;
    check_engine(&config, allow_cloud)?;

    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter(
            "Audio / Video",
            &[
                "mp3", "m4a", "wav", "wma", "aac", "flac", "mp4", "m4v", "mov", "wmv", "avi",
                "mkv", "3gp",
            ],
        )
        .add_filter("All files", &["*"])
        .pick_file()
        .await
    else {
        return Ok(());
    };

    CANCEL.store(false, Ordering::SeqCst);
    publish(&app, |job| {
        job.cues.clear();
        job.snapshot = Snapshot {
            status: Status::Running,
            file_name: file.file_name(),
            ..Snapshot::default()
        };
    });

    let path = file.path().to_path_buf();
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let worker_app = app.clone();
        // Media Foundation objects are tied to their thread, so the whole job runs on one.
        let result = tokio::task::spawn_blocking(move || {
            // Continuing after a change would make this job and dictation reload the model in turns.
            let unchanged = || crate::runtime_stt_config().as_ref() == Some(&config);
            run(&path, &config, &CANCEL, unchanged, |processed, total, cue| {
                publish(&worker_app, |job| {
                    job.snapshot.processed_seconds = processed;
                    job.snapshot.total_seconds = total;
                    if let Some(cue) = cue {
                        if !job.snapshot.text.is_empty() {
                            job.snapshot.text.push('\n');
                        }
                        job.snapshot.text.push_str(&cue.text);
                        job.cues.push(cue);
                    }
                });
            })
        })
        .await
        .unwrap_or_else(|e| Err(JobError::new("decode", e.to_string())));

        publish(&app, |job| match result {
            Ok(status) => job.snapshot.status = status,
            Err(error) => {
                job.snapshot.status = Status::Failed;
                job.snapshot.error = Some(error);
            }
        });
    });
    Ok(())
}

/// Blocking. Calls `progress(processed_seconds, total_seconds, cue)` after every segment.
fn run(
    path: &Path,
    config: &SttConfig,
    cancel: &AtomicBool,
    settings_unchanged: impl Fn() -> bool,
    mut progress: impl FnMut(f64, f64, Option<Cue>),
) -> Result<Status, JobError> {
    let mut decoder = decoder::AudioDecoder::open(path)?;
    let total = decoder.duration_seconds();
    let mut segmenter = Segmenter::default();
    progress(0.0, total, None);

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Ok(Status::Cancelled);
        }
        let chunk = decoder.read()?;
        let ended = chunk.is_none();
        let mut before_gap =
            chunk.and_then(|(start_seconds, samples)| segmenter.push(start_seconds, samples));
        while let Some((start, segment)) = before_gap.take().or_else(|| segmenter.next(ended)) {
            if cancel.load(Ordering::SeqCst) {
                return Ok(Status::Cancelled);
            }
            if !settings_unchanged() {
                return Err(JobError::new("settingsChanged", ""));
            }
            let end = start + segment.len();
            let Some(cue) = transcribe_segment(config, cancel, start, segment)? else {
                return Ok(Status::Cancelled);
            };
            let processed = end as f64 / RATE as f64;
            // A declared duration can be slightly short.
            let total = if total > 0.0 {
                total.max(processed)
            } else {
                0.0
            };
            progress(processed, total, cue);
        }
        if ended {
            return Ok(Status::Done);
        }
    }
}

/// Connection failures, rate limits and server errors of the cloud API. Matches the messages built
/// in `stt`; authentication and invalid-request errors are not retried.
fn is_transient(error: &str) -> bool {
    [
        "OpenAI transcription request failed",
        "Failed to read response",
        "OpenAI transcription error (429",
        "OpenAI transcription error (5",
    ]
    .iter()
    .any(|prefix| error.starts_with(prefix))
}

/// `Ok(None)` when cancelled while waiting to retry.
fn with_retries(
    cancel: &AtomicBool,
    mut delay: Duration,
    mut attempt: impl FnMut() -> Result<String, String>,
) -> Result<Option<String>, String> {
    let mut retries = 0;
    loop {
        match attempt() {
            Err(error) if retries < CLOUD_RETRIES && is_transient(&error) => {}
            result => return result.map(Some),
        }
        let waited = std::time::Instant::now();
        loop {
            if cancel.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if waited.elapsed() >= delay {
                break;
            }
            std::thread::sleep(delay.min(Duration::from_millis(100)));
        }
        delay *= 2;
        retries += 1;
    }
}

/// The outer `None` means cancelled, the inner one a segment without speech.
fn transcribe_segment(
    config: &SttConfig,
    cancel: &AtomicBool,
    start: usize,
    segment: Vec<f32>,
) -> Result<Option<Option<Cue>>, JobError> {
    let Some((from, to)) = audible_range(&segment) else {
        return Ok(Some(None));
    };
    let audio = Arc::new(segment);
    let text = with_retries(cancel, RETRY_DELAY, || {
        tauri::async_runtime::block_on(stt::transcribe(config, audio.clone()))
    })
    .map_err(|e| JobError::new("engine", e))?;
    let Some(text) = text else {
        return Ok(None);
    };
    let text = stt::sanitize_transcript_text(&text);
    Ok(Some((!text.is_empty()).then(|| Cue {
        start_ms: samples_to_ms(start + from),
        end_ms: samples_to_ms(start + to),
        text,
    })))
}

fn samples_to_ms(samples: usize) -> u64 {
    samples as u64 * 1000 / TARGET_SAMPLE_RATE as u64
}

/// The sample range from the first to the last frame that is not silence.
fn audible_range(segment: &[f32]) -> Option<(usize, usize)> {
    let audible = |frame: &[f32]| !is_effective_silence(frame);
    let first = segment.chunks(FRAME_SAMPLES).position(audible)?;
    let last = segment.chunks(FRAME_SAMPLES).rposition(audible)?;
    Some((
        first * FRAME_SAMPLES,
        ((last + 1) * FRAME_SAMPLES).min(segment.len()),
    ))
}

/// Turns decoded chunks into segments, holding at most one segment plus one chunk.
#[derive(Default)]
struct Segmenter {
    buffer: Vec<f32>,
    /// Position of `buffer[0]` on the file's timeline, in samples.
    start: usize,
}

impl Segmenter {
    /// A late first sample or a gap becomes silence, so cue times stay in step with the video.
    /// Across a gap too long to buffer, returns the audio before it and jumps ahead. Call `next`
    /// until it returns `None` before pushing again.
    fn push(&mut self, start_seconds: f64, samples: Vec<f32>) -> Option<(usize, Vec<f32>)> {
        let position = (start_seconds * RATE as f64) as usize;
        let gap = position.saturating_sub(self.start + self.buffer.len());
        let mut before_gap = None;
        if gap > MAX_GAP_SAMPLES {
            if !self.buffer.is_empty() {
                before_gap = Some((self.start, std::mem::take(&mut self.buffer)));
            }
            self.start = position;
        } else if gap > FRAME_SAMPLES {
            self.buffer.resize(self.buffer.len() + gap, 0.0);
        }
        self.buffer.extend(samples);
        before_gap
    }

    fn next(&mut self, ended: bool) -> Option<(usize, Vec<f32>)> {
        let len = if self.buffer.len() > SEGMENT_SECONDS.1 * RATE {
            stt::split_segments(&self.buffer, SEGMENT_SECONDS)[0].len()
        } else if ended && !self.buffer.is_empty() {
            self.buffer.len()
        } else {
            return None;
        };
        let start = self.start;
        self.start += len;
        Some((start, self.buffer.drain(..len).collect()))
    }
}

fn srt_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn to_srt(cues: &[Cue]) -> String {
    cues.iter()
        .enumerate()
        .map(|(index, cue)| {
            // A line break inside a cue could end it early.
            let text = cue.text.split_whitespace().collect::<Vec<_>>().join(" ");
            format!(
                "{}\r\n{} --> {}\r\n{text}\r\n\r\n",
                index + 1,
                srt_time(cue.start_ms),
                srt_time(cue.end_ms),
            )
        })
        .collect()
}

/// Shows the save dialog and writes the transcript there. `Ok(false)` means the user cancelled.
pub async fn save(format: &str) -> Result<bool, JobError> {
    let extension = match format {
        "txt" => "txt",
        "srt" => "srt",
        _ => return Err(JobError::new("save", "Unknown format")),
    };
    // Copy before the dialog opens, so a job started meanwhile cannot change what is saved.
    let (content, file_name) = {
        let job = job();
        if job.cues.is_empty() {
            return Err(JobError::new("save", "No transcript"));
        }
        let content = if extension == "srt" {
            to_srt(&job.cues)
        } else {
            job.snapshot.text.replace('\n', "\r\n")
        };
        let stem = Path::new(&job.snapshot.file_name)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "transcript".into());
        (content, format!("{stem}.{extension}"))
    };

    let Some(file) = rfd::AsyncFileDialog::new()
        .add_filter(extension.to_uppercase(), &[extension])
        .set_file_name(file_name)
        .save_file()
        .await
    else {
        return Ok(false);
    };
    tokio::fs::write(file.path(), format!("\u{feff}{content}"))
        .await
        .map_err(|e| JobError::new("save", e.to_string()))?;
    Ok(true)
}

#[cfg(test)]
mod tests;
