//! Speech-to-Text engines using OpenAI transcription and local models.
//!
//! Phase 2 implementation:
//! - Open microphone via `cpal` (audio_capture module)
//! - On stop, transcribe the buffered audio once; the sherpa engines transcribe completed
//!   segments during the recording and only the tail after it
//! - Emit Tauri events:
//!     `stt://start`         — recording began
//!     `stt://final`         — final transcript ready
//!     `stt://stop`          — recording ended
//!     `stt://error`         — transcription failed
//!     `stt://level`         — live input level while recording
//!     `stt://retry-expired` — audio of a failed transcription was discarded

use crate::audio_capture::{self, is_effective_silence, CaptureHandle, TARGET_SAMPLE_RATE};
use crate::llm::{LlmProvider, HTTP_CLIENT};
use crate::model_download::{DownloadArtifact, ModelDownload};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::Emitter;

mod api_keys;
mod models;
mod sherpa;

pub(crate) use sherpa::split_segments;

/// Which STT backend to use.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum SttEngine {
    OpenAi,
    #[serde(alias = "local")]
    LocalWhisper,
    SenseVoice,
    Moonshine,
    Qwen3Asr,
}

/// The speech settings shared by recording, warm-up and retry.
#[derive(Clone, PartialEq)]
pub struct SttConfig {
    pub engine: SttEngine,
    pub model_path: String,
    pub language: String,
    pub vocabulary: Vec<String>,
}

/// Recorded samples, shared so a failed transcription can be retried without copying them.
type Audio = Arc<Vec<f32>>;

/// Runtime capabilities — which engines are compiled in.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SttCapabilities {
    pub openai_available: bool,
    pub local_available: bool,
    pub sensevoice_available: bool,
    pub moonshine_available: bool,
    pub qwen3_asr_available: bool,
}

pub fn get_capabilities() -> SttCapabilities {
    SttCapabilities {
        openai_available: true,
        local_available: true,
        sensevoice_available: true,
        moonshine_available: true,
        qwen3_asr_available: true,
    }
}

pub use models::LocalSttModel;

/// Global recording handle — only one recording at a time.
static CAPTURE: Mutex<Option<Recording>> = Mutex::new(None);

struct Recording {
    handle: CaptureHandle,
    /// Background transcription and the settings it runs with. Dropping it cancels it.
    live: Option<(SttConfig, sherpa::LiveTranscription)>,
}

/// A transcription owns the capture lifecycle until its final event has been emitted,
/// so a new recording cannot start while the previous one is still finalizing.
static TRANSCRIPTION_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Audio of the last failed (or still running) transcription. Held in memory only.
static FAILED_AUDIO: Mutex<Option<RetainedAudio>> = Mutex::new(None);
const RETAINED_AUDIO_TTL: Duration = Duration::from_secs(10 * 60);
const LOCAL_AUDIO_REFUSED_MESSAGE: &str =
    "這段錄音是在使用本機辨識引擎時錄製的，不會上傳到雲端。錄音已捨棄，請重新錄音。";
const LEVEL_INTERVAL: Duration = Duration::from_millis(70);
static MODEL_DOWNLOAD: ModelDownload = ModelDownload::new("stt://model-download-progress");

struct TranscriptionGuard;

impl Drop for TranscriptionGuard {
    fn drop(&mut self) {
        TRANSCRIPTION_ACTIVE.store(false, Ordering::SeqCst);
    }
}

fn claim_transcription(transcription_active: &AtomicBool) -> bool {
    transcription_active
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
}

/// Returns true while a finished recording is still being transcribed.
pub fn is_transcribing() -> bool {
    TRANSCRIPTION_ACTIVE.load(Ordering::SeqCst)
}

struct LocalWhisperContextCache {
    model_path: String,
    context: Arc<whisper_rs::WhisperContext>,
}

/// Cache loaded whisper context so local STT doesn't reload model every request.
static LOCAL_WHISPER_CONTEXT: Mutex<Option<LocalWhisperContextCache>> = Mutex::new(None);

fn neuropen_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or("Cannot find home directory")?;
    let dir = home.join(".neuropen");
    if !dir.exists() {
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Failed to create .neuropen dir: {e}"))?;
    }
    Ok(dir)
}

pub fn list_local_stt_models() -> Result<Vec<LocalSttModel>, String> {
    models::list_local_stt_models()
}

pub async fn install_local_stt_model(
    app: tauri::AppHandle,
    model_id: String,
) -> Result<LocalSttModel, String> {
    let entry = models::catalog_entry_by_id(&model_id)
        .ok_or_else(|| format!("Unknown local STT model id: {model_id}"))?;
    let artifacts: Vec<DownloadArtifact> = models::install_artifacts(entry)?
        .into_iter()
        .map(|artifact| DownloadArtifact {
            path: artifact.path,
            url: artifact.download_url.to_string(),
        })
        .collect();
    if !artifacts.iter().all(|artifact| artifact.path.is_file()) {
        MODEL_DOWNLOAD
            .run(&app, &model_id, &artifacts, async { Ok(()) })
            .await?;
    }

    models::list_local_stt_models()?
        .into_iter()
        .find(|model| model.id == model_id)
        .ok_or_else(|| "Installed model not found in catalog".to_string())
}

pub fn cancel_local_stt_download() -> bool {
    MODEL_DOWNLOAD.cancel()
}

pub fn delete_local_stt_model(model_id: String) -> Result<(), String> {
    models::delete_local_stt_model(model_id)
}

pub fn set_api_key(provider: &LlmProvider, key: String) -> Result<(), String> {
    api_keys::set_api_key(provider, key)
}

pub fn has_api_key(provider: &LlmProvider) -> bool {
    api_keys::has_api_key(provider)
}

pub fn set_stt_api_key(key: String) -> Result<(), String> {
    api_keys::set_stt_api_key(key)
}

pub fn has_stt_api_key() -> Result<bool, String> {
    api_keys::has_stt_api_key()
}

pub(crate) fn get_stt_api_key() -> Result<String, String> {
    api_keys::get_stt_api_key()
}

pub(crate) fn get_api_key(provider: &LlmProvider) -> Result<String, String> {
    api_keys::get_api_key(provider)
}

#[derive(Debug, Clone, Serialize)]
pub struct SttResult {
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SttError {
    pub message: String,
    pub can_retry: bool,
}

fn emit_error(app: &tauri::AppHandle, message: String, can_retry: bool) {
    let _ = app.emit("stt://error", SttError { message, can_retry });
}

struct RetainedAudio {
    audio: Audio,
    /// Recorded for a local engine, so it must never be uploaded.
    local: bool,
    /// Identifies the failure an expiry timer belongs to.
    generation: u64,
}

type RetainedSlot = Mutex<Option<RetainedAudio>>;

fn next_generation() -> u64 {
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn lock_retained(slot: &RetainedSlot) -> std::sync::MutexGuard<'_, Option<RetainedAudio>> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn retain_audio(slot: &RetainedSlot, audio: Audio, engine: &SttEngine) {
    *lock_retained(slot) = Some(RetainedAudio {
        audio,
        local: *engine != SttEngine::OpenAi,
        generation: next_generation(),
    });
}

/// Drops the audio after a success. After a failure returns the generation to expire, or
/// `None` when there is nothing left to retry.
fn settle_retained_audio(slot: &RetainedSlot, succeeded: bool) -> Option<u64> {
    let mut retained = lock_retained(slot);
    if succeeded {
        *retained = None;
    }
    retained.as_mut().map(|entry| {
        entry.generation = next_generation();
        entry.generation
    })
}

/// Drops the audio unless a newer recording or retry has taken over since the failure.
fn expire_retained_audio(slot: &RetainedSlot, generation: u64) -> bool {
    let mut retained = lock_retained(slot);
    let expired = retained
        .as_ref()
        .is_some_and(|entry| entry.generation == generation);
    if expired {
        *retained = None;
    }
    expired
}

/// Claims the transcription lease for a retry. `Ok(None)` means the audio was recorded for a
/// local engine and has been discarded instead of being sent to a cloud one.
fn claim_retry(
    recording: bool,
    transcribing: &AtomicBool,
    slot: &RetainedSlot,
    engine: &SttEngine,
) -> Result<Option<Audio>, String> {
    if recording {
        return Err("Already recording".into());
    }
    if !claim_transcription(transcribing) {
        return Err("Previous transcription is still processing".into());
    }
    let mut retained = lock_retained(slot);
    let Some(entry) = retained.as_mut() else {
        transcribing.store(false, Ordering::SeqCst);
        return Err("No failed recording to retry".into());
    };
    if entry.local && *engine == SttEngine::OpenAi {
        *retained = None;
        transcribing.store(false, Ordering::SeqCst);
        return Ok(None);
    }
    // A pending expiry must not remove the audio from under the running retry.
    entry.generation = next_generation();
    Ok(Some(entry.audio.clone()))
}

pub fn discard_failed_recording() {
    *lock_retained(&FAILED_AUDIO) = None;
}

/// Opens a capture into an empty slot; the previous failed audio is dropped only if it succeeds.
fn begin_capture<T>(
    capture: &mut Option<T>,
    retained: &RetainedSlot,
    start: impl FnOnce() -> Result<T, String>,
) -> Result<(), String> {
    if capture.is_some() {
        return Err("Already recording".into());
    }
    *capture = Some(start()?);
    *lock_retained(retained) = None;
    Ok(())
}

/// Starts microphone capture.
/// Emits `stt://start` immediately.
pub fn start_recording(app: tauri::AppHandle, config: Option<SttConfig>) -> Result<(), String> {
    if is_transcribing() {
        return Err("Previous transcription is still processing".into());
    }

    // Keep the check and assignment under one lock so concurrent command calls
    // cannot create two captures and overwrite the first handle.
    let read_level = {
        let mut guard = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        // Recheck after acquiring the capture lock. A previous recording may
        // have claimed its final-transcription lease while this call waited.
        if is_transcribing() {
            return Err("Previous transcription is still processing".into());
        }
        begin_capture(&mut guard, &FAILED_AUDIO, || {
            let handle = audio_capture::start()?;
            let live = config.as_ref().and_then(|config| {
                let engine = sherpa_engine(&config.engine)?;
                let worker = sherpa::start_live(engine, config.clone(), handle.sample_buffer());
                Some((config.clone(), worker))
            });
            Ok(Recording { handle, live })
        })?;
        guard
            .as_ref()
            .map(|recording| recording.handle.level_reader())
            .ok_or("Recording not started")?
    };

    let _ = app.emit("stt://start", ());
    let level_app = app.clone();
    // The thread ends by itself once the capture is stopped or cancelled.
    std::thread::spawn(move || loop {
        std::thread::sleep(LEVEL_INTERVAL);
        let Some(level) = read_level() else {
            break;
        };
        let _ = level_app.emit("stt://level", serde_json::json!({ "level": level }));
    });
    if let Some(config) = config {
        warm_up(config);
    }
    println!("[stt] Recording started");
    Ok(())
}

/// Discard a buffered recording without transcribing or sending its audio.
pub fn cancel_recording(app: tauri::AppHandle) -> Result<(), String> {
    let mut guard = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
    if let Some(recording) = guard.take() {
        recording.handle.stop();
        let _ = app.emit("stt://stop", ());
    }
    Ok(())
}

/// Stops recording, transcribes via the selected engine, and emits the transcript.
/// Returns immediately; transcription runs in the background.
pub fn stop_recording(app: tauri::AppHandle, config: SttConfig) -> Result<(), String> {
    // Always take and stop the capture handle first, so recording is guaranteed to stop
    // even if the API key is missing or other errors occur.
    let (recording, claimed) = {
        let mut guard = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        let recording = guard.take().ok_or("Not recording")?;
        // Claim before releasing CAPTURE so a new recording cannot begin
        // between taking this handle and owning its final transcript.
        (recording, claim_transcription(&TRANSCRIPTION_ACTIVE))
    };
    let samples = recording.handle.stop();
    if !claimed {
        return Err("Previous transcription is still processing".into());
    }
    let transcription_guard = TranscriptionGuard;

    let _ = app.emit("stt://stop", ());
    println!(
        "[stt] Recording stopped, {} samples captured",
        samples.len()
    );

    if samples.is_empty() {
        emit_error(&app, "No audio captured".into(), false);
        return Ok(());
    }

    if is_effective_silence(&samples) {
        println!("[stt] Effective silence detected; skipping transcript");
        let _ = app.emit(
            "stt://final",
            SttResult {
                text: String::new(),
            },
        );
        return Ok(());
    }

    let audio = Arc::new(samples);
    retain_audio(&FAILED_AUDIO, audio.clone(), &config.engine);
    let live = recording
        .live
        .filter(|(used, _)| *used == config)
        .map(|(_, worker)| worker);
    spawn_transcription(app, config, audio, live, transcription_guard);
    Ok(())
}

/// Transcribes the retained audio of a failed transcription again.
pub fn retry_transcription(app: tauri::AppHandle, config: SttConfig) -> Result<(), String> {
    let claimed = {
        // Holding CAPTURE keeps a new recording from starting before the claim.
        let capture = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        claim_retry(
            capture.is_some(),
            &TRANSCRIPTION_ACTIVE,
            &FAILED_AUDIO,
            &config.engine,
        )?
    };
    match claimed {
        Some(audio) => spawn_transcription(app, config, audio, None, TranscriptionGuard),
        None => emit_error(&app, LOCAL_AUDIO_REFUSED_MESSAGE.into(), false),
    }
    Ok(())
}

/// Forgets the audio of an old failure and withdraws the retry offer for it.
fn schedule_expiry(app: tauri::AppHandle, generation: u64) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(RETAINED_AUDIO_TTL).await;
        if expire_retained_audio(&FAILED_AUDIO, generation) {
            let _ = app.emit("stt://retry-expired", ());
        }
    });
}

fn spawn_transcription(
    app: tauri::AppHandle,
    config: SttConfig,
    audio: Audio,
    live: Option<sherpa::LiveTranscription>,
    transcription_guard: TranscriptionGuard,
) {
    let duration_secs = audio.len() as f32 / TARGET_SAMPLE_RATE as f32;
    println!("[stt] Audio duration: {:.2}s", duration_secs);
    tauri::async_runtime::spawn(async move {
        let _transcription_guard = transcription_guard;
        let stt_start = std::time::Instant::now();
        let result = transcribe_by_engine(&config, audio, live).await;
        let stt_duration_ms = stt_start.elapsed().as_millis() as u64;
        let expiry = settle_retained_audio(&FAILED_AUDIO, result.is_ok());
        match result {
            Ok(raw_text) => {
                #[cfg(debug_assertions)]
                println!("[stt] Raw transcript: {:?}", raw_text);
                let text = sanitize_transcript_text(&raw_text);
                #[cfg(debug_assertions)]
                if text != raw_text {
                    println!("[stt] Sanitized transcript: {:?}", text);
                }
                // Feature 13: emit STT duration metric
                let _ = app.emit(
                    "stt://metrics",
                    serde_json::json!({
                        "durationMs": stt_duration_ms,
                        "audioLengthSecs": duration_secs,
                    }),
                );
                let _ = app.emit("stt://final", SttResult { text });
            }
            Err(e) => {
                // Server error bodies can echo the transcript or vocabulary.
                #[cfg(debug_assertions)]
                eprintln!("[stt] Transcription error: {e}");
                emit_error(&app, e, expiry.is_some());
                if let Some(generation) = expiry {
                    schedule_expiry(app, generation);
                }
            }
        }
    });
}

/// Prepares the engine while the user is still speaking. Failures are ignored here because
/// the transcription that follows reports them.
fn warm_up(config: SttConfig) {
    tauri::async_runtime::spawn(async move {
        match config.engine {
            SttEngine::OpenAi => {
                // No credentials and no audio: this only leaves a pooled connection behind.
                let _ = HTTP_CLIENT
                    .head(OPENAI_TRANSCRIPTION_URL)
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await;
            }
            SttEngine::LocalWhisper => {
                let _ = tokio::task::spawn_blocking(move || {
                    whisper_context(&validate_whisper_model_path(&config.model_path)?).map(drop)
                })
                .await;
            }
            _ => {
                if let Some(engine) = sherpa_engine(&config.engine) {
                    sherpa::warm_up(engine, config).await;
                }
            }
        }
    });
}

fn sherpa_engine(engine: &SttEngine) -> Option<sherpa::SherpaEngine> {
    match engine {
        SttEngine::SenseVoice => Some(sherpa::SherpaEngine::SenseVoice),
        SttEngine::Moonshine => Some(sherpa::SherpaEngine::Moonshine),
        SttEngine::Qwen3Asr => Some(sherpa::SherpaEngine::Qwen3Asr),
        SttEngine::OpenAi | SttEngine::LocalWhisper => None,
    }
}

/// Returns true if currently recording.
pub fn is_recording() -> bool {
    CAPTURE
        .lock()
        .map(|g| g.as_ref().map_or(false, |r| r.handle.is_recording()))
        .unwrap_or(false)
}

/// Validate that a user-supplied model path is safe to load.
/// Must be absolute, point to an existing file or directory, and resolve cleanly (no `..` tricks).
pub(crate) fn validate_model_path(model_path: &str) -> Result<PathBuf, String> {
    if model_path.is_empty() {
        return Err("未設定本地模型路徑。請在設定中填入模型檔路徑。".into());
    }

    let p = std::path::Path::new(model_path);

    if !p.is_absolute() {
        return Err("模型路徑必須為絕對路徑。".into());
    }

    let canonical = p
        .canonicalize()
        .map_err(|e| format!("無法解析模型路徑：{e}"))?;

    if !canonical.exists() {
        return Err("模型路徑不存在。".into());
    }

    Ok(canonical)
}

/// Transcribes audio that does not come from a live recording.
pub(crate) async fn transcribe(config: &SttConfig, audio: Audio) -> Result<String, String> {
    transcribe_by_engine(config, audio, None).await
}

/// Central routing for all STT engines.
async fn transcribe_by_engine(
    config: &SttConfig,
    audio: Audio,
    live: Option<sherpa::LiveTranscription>,
) -> Result<String, String> {
    if let Some(engine) = sherpa_engine(&config.engine) {
        return sherpa::transcribe(engine, config, audio, live).await;
    }
    match config.engine {
        SttEngine::OpenAi => transcribe_openai(config, &audio).await,
        _ => transcribe_local(config, audio).await,
    }
}

/// Vocabulary terms every engine can accept: angle brackets and control characters (line
/// breaks, NUL) are rejected by the cloud API or break the native string conversions.
fn usable_terms(vocabulary: &[String]) -> impl Iterator<Item = &str> {
    vocabulary.iter().map(|term| term.trim()).filter(|term| {
        !term.is_empty() && !term.contains(|c: char| c == '<' || c == '>' || c.is_control())
    })
}

/// Joins the usable terms that fit in `max_bytes`, for engines with a prompt budget.
fn join_terms(vocabulary: &[String], separator: &str, max_bytes: usize) -> Option<String> {
    let mut joined = String::new();
    for term in usable_terms(vocabulary) {
        let separator = if joined.is_empty() { "" } else { separator };
        if joined.len() + separator.len() + term.len() > max_bytes {
            continue;
        }
        joined.push_str(separator);
        joined.push_str(term);
    }
    (!joined.is_empty()).then_some(joined)
}

fn validate_whisper_model_path(model_path: &str) -> Result<String, String> {
    let canonical = validate_model_path(model_path)?;
    match canonical.extension().and_then(|ext| ext.to_str()) {
        Some("bin") => Ok(canonical.to_string_lossy().to_string()),
        _ => Err("Whisper 模型路徑必須指向 .bin 檔案。".into()),
    }
}

/// Returns the cached whisper context, loading it first if needed. Blocking: the cache stays
/// locked during the load, so a concurrent caller waits and then reuses the result.
fn whisper_context(model_path: &str) -> Result<Arc<whisper_rs::WhisperContext>, String> {
    use whisper_rs::{WhisperContext, WhisperContextParameters};

    let mut cache = LOCAL_WHISPER_CONTEXT
        .lock()
        .map_err(|e| format!("Local model cache lock poisoned: {e}"))?;
    if let Some(cached) = cache
        .as_ref()
        .filter(|cached| cached.model_path == model_path)
    {
        return Ok(cached.context.clone());
    }

    #[cfg(feature = "local-stt-gpu")]
    let mut context_params = WhisperContextParameters::default();
    #[cfg(not(feature = "local-stt-gpu"))]
    let context_params = WhisperContextParameters::default();
    #[cfg(feature = "local-stt-gpu")]
    {
        context_params.use_gpu(true);
    }
    let context = Arc::new(
        WhisperContext::new_with_params(model_path, context_params)
            .map_err(|e| format!("Failed to load model: {e}"))?,
    );
    *cache = Some(LocalWhisperContextCache {
        model_path: model_path.to_string(),
        context: context.clone(),
    });
    Ok(context)
}

/// whisper.cpp keeps only the last 223 or so prompt tokens, which would drop the first terms.
/// Chinese can take about one token per two bytes, so stay well below that.
const WHISPER_PROMPT_MAX_BYTES: usize = 400;

/// Transcribe audio using local whisper.cpp via whisper-rs.
async fn transcribe_local(config: &SttConfig, samples: Audio) -> Result<String, String> {
    use whisper_rs::{FullParams, SamplingStrategy};

    let model_path = validate_whisper_model_path(&config.model_path)?;
    let stt_language = config.language.clone();
    let prompt = join_terms(&config.vocabulary, ", ", WHISPER_PROMPT_MAX_BYTES);

    tokio::task::spawn_blocking(move || {
        let ctx = whisper_context(&model_path)?;
        let mut state = ctx
            .create_state()
            .map_err(|e| format!("State error: {e}"))?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        // Force transcription mode (never auto-translate to English).
        params.set_translate(false);
        params.set_language(normalize_stt_language(&stt_language));
        if let Some(prompt) = &prompt {
            params.set_initial_prompt(prompt);
        }
        params.set_no_context(true);
        params.set_print_realtime(false);
        params.set_print_progress(false);
        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4) as i32)
            .unwrap_or(2);
        params.set_n_threads(n_threads);
        state
            .full(params, &samples)
            .map_err(|e| format!("Transcription failed: {e}"))?;

        let n = state.full_n_segments();
        let mut result = String::new();
        for i in 0..n {
            if let Some(seg) = state.get_segment(i) {
                if let Ok(text) = seg.to_str_lossy() {
                    result.push_str(&text);
                }
            }
        }
        Ok(result.trim().to_string())
    })
    .await
    .map_err(|e| format!("Blocking task panicked: {e}"))?
}

/// Drops transcripts that are nothing but a short bracketed credit or sign-off, which speech
/// models hallucinate on near-silent audio. Any other text is what the user said and is kept.
pub(crate) fn sanitize_transcript_text(text: &str) -> String {
    let trimmed = text.trim();
    let inner =
        trimmed.trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')') || c.is_whitespace());
    let fully_bracketed = trimmed.starts_with(['[', '(']) && trimmed.ends_with([']', ')']);
    let is_artifact = inner.is_empty()
        || (fully_bracketed
            && inner.chars().count() <= 24
            && ["字幕製作", "字幕组", "CC字幕", "拜拜"]
                .iter()
                .any(|marker| inner.contains(marker)));
    if is_artifact {
        String::new()
    } else {
        trimmed.to_string()
    }
}

/// Encode f32 PCM samples as a WAV file in memory (16kHz mono 16-bit).
fn encode_wav(samples: &[f32]) -> Vec<u8> {
    let num_samples = samples.len();
    let bits_per_sample: u16 = 16;
    let num_channels: u16 = 1;
    let sample_rate: u32 = TARGET_SAMPLE_RATE;
    let byte_rate = sample_rate * (num_channels as u32) * (bits_per_sample as u32 / 8);
    let block_align = num_channels * (bits_per_sample / 8);
    let data_size = (num_samples * 2) as u32;
    let file_size = 36 + data_size;

    let mut buf = Vec::with_capacity(44 + data_size as usize);

    // RIFF header
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&file_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");

    // fmt chunk
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&num_channels.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&block_align.to_le_bytes());
    buf.extend_from_slice(&bits_per_sample.to_le_bytes());

    // data chunk
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_size.to_le_bytes());

    for &sample in samples {
        let clamped = sample.clamp(-1.0, 1.0);
        let i16_val = (clamped * i16::MAX as f32) as i16;
        buf.extend_from_slice(&i16_val.to_le_bytes());
    }

    buf
}

fn normalize_stt_language(language: &str) -> Option<&'static str> {
    match language.trim().to_lowercase().as_str() {
        "" | "auto" => None,
        "zh" | "zh-tw" | "zh-cn" => Some("zh"),
        "en" | "en-us" | "en-gb" => Some("en"),
        "ja" | "ja-jp" => Some("ja"),
        "ko" | "ko-kr" => Some("ko"),
        "de" | "de-de" => Some("de"),
        "fr" | "fr-fr" => Some("fr"),
        "es" | "es-es" => Some("es"),
        "ru" | "ru-ru" => Some("ru"),
        "ar" | "ar-sa" => Some("ar"),
        _ => None,
    }
}

const DEFAULT_OPENAI_STT_MODEL: &str = "gpt-transcribe";
const OPENAI_TRANSCRIPTION_URL: &str = "https://api.openai.com/v1/audio/transcriptions";
/// The API documents no maximum but asks for short keyword lists.
const OPENAI_MAX_KEYWORDS: usize = 100;

fn normalize_openai_stt_model(model: &str) -> Result<&'static str, String> {
    match model.trim() {
        // Saved names of retired models are upgraded.
        ""
        | "openai-whisper-api"
        | "whisper-1"
        | "gpt-4o-mini-transcribe"
        | DEFAULT_OPENAI_STT_MODEL => Ok(DEFAULT_OPENAI_STT_MODEL),
        unsupported => Err(format!("Unsupported OpenAI STT model: {unsupported}")),
    }
}

fn parse_openai_transcription_response(body: &str) -> Result<String, String> {
    let parsed: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Failed to parse response: {e}"))?;
    parsed["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "Unexpected response format".to_string())
}

const ERROR_DETAIL_MAX_CHARS: usize = 200;

/// The message stays on screen, so keep only the API's explanation and not the whole body.
pub(crate) fn openai_error_message(status: reqwest::StatusCode, body: &str) -> String {
    let parsed: Option<serde_json::Value> = serde_json::from_str(body).ok();
    let detail: String = parsed
        .as_ref()
        .and_then(|value| value["error"]["message"].as_str())
        .unwrap_or_default()
        .chars()
        .take(ERROR_DETAIL_MAX_CHARS)
        .collect();
    if detail.is_empty() {
        format!("OpenAI transcription error ({status})")
    } else {
        format!("OpenAI transcription error ({status}): {detail}")
    }
}

/// The API rejects uploads above 25 MB (about 13 minutes of 16 kHz WAV audio).
const OPENAI_SEGMENT_SECONDS: (usize, usize) = (540, 600);

/// Call the OpenAI transcription API for one final transcript.
async fn transcribe_openai(config: &SttConfig, samples: &[f32]) -> Result<String, String> {
    let api_key = get_stt_api_key()?;
    let model = normalize_openai_stt_model(&config.model_path)?;
    let mut transcript = String::new();
    for segment in sherpa::split_segments(samples, OPENAI_SEGMENT_SECONDS) {
        let text = transcribe_openai_segment(&api_key, model, segment, config).await?;
        sherpa::append_segment_text(&mut transcript, text.trim());
    }
    Ok(transcript)
}

async fn transcribe_openai_segment(
    api_key: &str,
    model: &'static str,
    samples: &[f32],
    config: &SttConfig,
) -> Result<String, String> {
    let wav_data = encode_wav(samples);

    println!(
        "[stt] Sending {} bytes of WAV to OpenAI transcription model {}",
        wav_data.len(),
        model
    );

    let part = reqwest::multipart::Part::bytes(wav_data)
        .file_name("audio.wav")
        .mime_str("audio/wav")
        .map_err(|e| format!("Failed to create multipart: {e}"))?;

    let mut form = reqwest::multipart::Form::new()
        .text("model", model)
        .part("file", part);
    if let Some(language) = normalize_stt_language(&config.language) {
        form = form.text("languages[]", language);
    }
    for keyword in usable_terms(&config.vocabulary).take(OPENAI_MAX_KEYWORDS) {
        form = form.text("keywords[]", keyword.to_string());
    }

    let audio_seconds = samples.len() as u64 / TARGET_SAMPLE_RATE as u64;
    let resp = HTTP_CLIENT
        .post(OPENAI_TRANSCRIPTION_URL)
        .timeout(Duration::from_secs(60 + audio_seconds / 5))
        .header("Authorization", format!("Bearer {api_key}"))
        .multipart(form)
        .send()
        .await
        .map_err(|e| format!("OpenAI transcription request failed: {e}"))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("Failed to read response: {e}"))?;

    if !status.is_success() {
        return Err(openai_error_message(status, &body));
    }

    parse_openai_transcription_response(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcription_claim_is_exclusive_until_finalization() {
        let processing = AtomicBool::new(false);

        assert!(claim_transcription(&processing));
        assert!(!claim_transcription(&processing));

        processing.store(false, Ordering::SeqCst);
        assert!(claim_transcription(&processing));
    }

    #[test]
    fn test_sanitize_subtitle_hallucination() {
        assert_eq!(sanitize_transcript_text("[(字幕製作:貝爾)]"), "");
    }

    #[test]
    fn test_sanitize_bracket_bye_hallucination() {
        assert_eq!(sanitize_transcript_text("[拜拜~]"), "");
    }

    #[test]
    fn sanitize_keeps_dictated_text_unchanged() {
        for text in [
            "我在做字幕製作的工作",
            "(見附件一)請查收",
            "請看附件 (第二版)",
            "拜拜",
            "謝謝 謝謝",
        ] {
            assert_eq!(sanitize_transcript_text(text), text);
        }
        assert_eq!(sanitize_transcript_text(" [ ] "), "");
    }

    #[test]
    fn test_effective_silence_detection() {
        let samples = vec![0.0001f32; 16000];
        assert!(is_effective_silence(&samples));
    }

    #[test]
    fn test_quiet_speech_like_audio_is_not_silence() {
        let samples = vec![0.02f32; 16000];
        assert!(!is_effective_silence(&samples));
    }

    #[test]
    fn openai_stt_retired_models_upgrade_to_default() {
        for model in [
            "",
            "openai-whisper-api",
            "whisper-1",
            "gpt-4o-mini-transcribe",
            DEFAULT_OPENAI_STT_MODEL,
        ] {
            assert_eq!(
                normalize_openai_stt_model(model).unwrap(),
                DEFAULT_OPENAI_STT_MODEL
            );
        }
        assert!(normalize_openai_stt_model("unknown-model").is_err());
    }

    #[test]
    fn vocabulary_drops_rejected_terms_and_respects_the_budget() {
        let vocabulary: Vec<String> = [
            " Tauri ", "", "a<b", "c>d", "e\nf", "g\0h", "語音", "NeuroPen",
        ]
        .iter()
        .map(|term| term.to_string())
        .collect();

        assert_eq!(
            usable_terms(&vocabulary).collect::<Vec<_>>(),
            ["Tauri", "語音", "NeuroPen"]
        );
        assert_eq!(join_terms(&vocabulary, ",", 12).unwrap(), "Tauri,語音");
        // An over-budget term is skipped, not a reason to drop the ones after it.
        assert_eq!(join_terms(&vocabulary, ",", 4), None);
        let long_first = ["a-very-long-term".to_string(), "Rust".to_string()];
        assert_eq!(join_terms(&long_first, ",", 8).unwrap(), "Rust");
        assert_eq!(join_terms(&[], ",", 100), None);
    }

    fn failed_slot(engine: SttEngine) -> RetainedSlot {
        let slot = Mutex::new(None);
        retain_audio(&slot, Arc::new(vec![0.5]), &engine);
        slot
    }

    #[test]
    fn audio_is_retained_after_failure_and_dropped_after_success() {
        let slot = failed_slot(SttEngine::OpenAi);

        assert!(settle_retained_audio(&slot, false).is_some());
        assert!(settle_retained_audio(&slot, true).is_none());
        // Discarded while a retry was running: a later failure cannot offer it again.
        assert!(settle_retained_audio(&slot, false).is_none());
    }

    #[test]
    fn only_a_successfully_started_recording_drops_retained_audio() {
        let slot = failed_slot(SttEngine::OpenAi);
        let mut capture: Option<()> = None;

        assert!(begin_capture(&mut capture, &slot, || Err("no device".into())).is_err());
        assert!(lock_retained(&slot).is_some());
        assert!(begin_capture(&mut capture, &slot, || Ok(())).is_ok());
        assert!(lock_retained(&slot).is_none());
        assert!(begin_capture(&mut capture, &slot, || Ok(())).is_err());
    }

    #[test]
    fn retry_excludes_recording_and_other_transcriptions() {
        let slot = failed_slot(SttEngine::OpenAi);
        let transcribing = AtomicBool::new(false);
        let retry = |recording| claim_retry(recording, &transcribing, &slot, &SttEngine::OpenAi);

        assert!(retry(true).is_err());
        assert!(!transcribing.load(Ordering::SeqCst));
        assert!(retry(false).unwrap().is_some());
        assert!(retry(false).is_err());

        transcribing.store(false, Ordering::SeqCst);
        *lock_retained(&slot) = None;
        assert!(retry(false).is_err());
        assert!(!transcribing.load(Ordering::SeqCst));
    }

    #[test]
    fn stale_expiry_keeps_newer_audio_and_running_retries() {
        let slot = failed_slot(SttEngine::OpenAi);
        let older = settle_retained_audio(&slot, false).unwrap();

        claim_retry(false, &AtomicBool::new(false), &slot, &SttEngine::OpenAi).unwrap();
        assert!(!expire_retained_audio(&slot, older));
        let newer = settle_retained_audio(&slot, false).unwrap();
        assert!(!expire_retained_audio(&slot, older));
        assert!(expire_retained_audio(&slot, newer));
        assert!(lock_retained(&slot).is_none());
    }

    #[test]
    fn audio_recorded_for_a_local_engine_is_never_retried_in_the_cloud() {
        let transcribing = AtomicBool::new(false);
        let slot = failed_slot(SttEngine::LocalWhisper);

        let local = claim_retry(false, &transcribing, &slot, &SttEngine::Qwen3Asr);
        assert!(local.unwrap().is_some());
        transcribing.store(false, Ordering::SeqCst);
        let cloud = claim_retry(false, &transcribing, &slot, &SttEngine::OpenAi);
        assert!(cloud.unwrap().is_none());
        assert!(lock_retained(&slot).is_none());
        assert!(!transcribing.load(Ordering::SeqCst));

        let slot = failed_slot(SttEngine::OpenAi);
        let to_local = claim_retry(false, &transcribing, &slot, &SttEngine::Moonshine);
        assert!(to_local.unwrap().is_some());
    }

    #[test]
    fn openai_errors_show_only_the_truncated_api_message() {
        let status = reqwest::StatusCode::BAD_REQUEST;
        let body =
            serde_json::json!({ "error": { "message": "錯".repeat(500) }, "echo": "secret" });
        let message = openai_error_message(status, &body.to_string());
        assert!(message.ends_with(&"錯".repeat(ERROR_DETAIL_MAX_CHARS)));
        assert!(!message.contains(&"錯".repeat(ERROR_DETAIL_MAX_CHARS + 1)));
        assert_eq!(
            openai_error_message(status, "<html>secret</html>"),
            "OpenAI transcription error (400 Bad Request)"
        );
    }

    #[test]
    fn parses_openai_stt_json_response() {
        let body = r#"{"text":"測試文字","languages":["zh"]}"#;
        assert_eq!(
            parse_openai_transcription_response(body).unwrap(),
            "測試文字"
        );
    }

    #[test]
    fn rejects_openai_stt_response_without_text() {
        let error = parse_openai_transcription_response(r#"{"languages":["zh"]}"#)
            .expect_err("missing text should fail");
        assert!(error.contains("Unexpected response format"));
    }
}
