//! Speech-to-Text engines using OpenAI transcription and local models.
//!
//! Phase 2 implementation:
//! - Open microphone via `cpal` (audio_capture module)
//! - On stop, transcribe the buffered audio once
//! - Emit Tauri events:
//!     `stt://start`         — recording began
//!     `stt://final`         — final transcript ready
//!     `stt://stop`          — recording ended
//!     `stt://error`         — transcription failed

use crate::audio_capture::{self, CaptureHandle, TARGET_SAMPLE_RATE};
use crate::llm::{LlmProvider, HTTP_CLIENT};
use crate::model_download::{DownloadArtifact, ModelDownload};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::Emitter;

mod api_keys;
mod models;
mod sherpa;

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
static CAPTURE: Mutex<Option<CaptureHandle>> = Mutex::new(None);

/// A transcription owns the capture lifecycle until its final event has been emitted,
/// so a new recording cannot start while the previous one is still finalizing.
static TRANSCRIPTION_ACTIVE: AtomicBool = AtomicBool::new(false);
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

pub fn has_stt_api_key() -> bool {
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
pub struct SttError {
    pub message: String,
}

/// Starts microphone capture.
/// Emits `stt://start` immediately.
pub fn start_recording(app: tauri::AppHandle) -> Result<(), String> {
    if is_transcribing() {
        return Err("Previous transcription is still processing".into());
    }

    // Keep the check and assignment under one lock so concurrent command calls
    // cannot create two captures and overwrite the first handle.
    {
        let mut guard = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        // Recheck after acquiring the capture lock. A previous recording may
        // have claimed its final-transcription lease while this call waited.
        if is_transcribing() {
            return Err("Previous transcription is still processing".into());
        }
        if guard.is_some() {
            return Err("Already recording".into());
        }
        *guard = Some(audio_capture::start()?);
    }

    let _ = app.emit("stt://start", ());
    println!("[stt] Recording started");
    Ok(())
}

/// Discard a buffered recording without transcribing or sending its audio.
pub fn cancel_recording(app: tauri::AppHandle) -> Result<(), String> {
    let mut guard = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
    if let Some(handle) = guard.take() {
        handle.stop();
        let _ = app.emit("stt://stop", ());
    }
    Ok(())
}

/// Stops recording, transcribes via the selected engine, and emits the transcript.
/// Returns immediately; transcription runs in the background.
pub fn stop_recording(
    app: tauri::AppHandle,
    engine: SttEngine,
    model_path: String,
    stt_language: String,
) -> Result<(), String> {
    // Always take and stop the capture handle first, so recording is guaranteed to stop
    // even if the API key is missing or other errors occur.
    let (handle, claimed) = {
        let mut guard = CAPTURE.lock().map_err(|e| format!("Lock poisoned: {e}"))?;
        let handle = guard.take().ok_or("Not recording")?;
        // Claim before releasing CAPTURE so a new recording cannot begin
        // between taking this handle and owning its final transcript.
        (handle, claim_transcription(&TRANSCRIPTION_ACTIVE))
    };
    let samples = handle.stop();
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
        let _ = app.emit(
            "stt://error",
            SttError {
                message: "No audio captured".into(),
            },
        );
        return Ok(());
    }

    // Check API key after stopping — recording is already stopped at this point
    let api_key = if engine == SttEngine::OpenAi {
        match get_stt_api_key() {
            Ok(k) => Some(k),
            Err(e) => {
                let _ = app.emit("stt://error", SttError { message: e });
                return Ok(());
            }
        }
    } else {
        None
    };

    let duration_secs = samples.len() as f32 / TARGET_SAMPLE_RATE as f32;
    println!("[stt] Audio duration: {:.2}s", duration_secs);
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

    // Spawn async task to transcribe
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let _transcription_guard = transcription_guard;
        let stt_start = std::time::Instant::now();
        let result = transcribe_by_engine(
            &engine,
            api_key.as_deref(),
            &model_path,
            &samples,
            &stt_language,
        )
        .await;
        let stt_duration_ms = stt_start.elapsed().as_millis() as u64;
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
                let _ = app_clone.emit(
                    "stt://metrics",
                    serde_json::json!({
                        "durationMs": stt_duration_ms,
                        "audioLengthSecs": duration_secs,
                    }),
                );
                let _ = app_clone.emit("stt://final", SttResult { text });
            }
            Err(e) => {
                eprintln!("[stt] Transcription error: {e}");
                let _ = app_clone.emit("stt://error", SttError { message: e });
            }
        }
    });

    Ok(())
}

/// Returns true if currently recording.
pub fn is_recording() -> bool {
    CAPTURE
        .lock()
        .map(|g| g.as_ref().map_or(false, |h| h.is_recording()))
        .unwrap_or(false)
}

/// Validate that a user-supplied model path is safe to load.
/// Must be absolute, point to an existing file or directory, and resolve cleanly (no `..` tricks).
fn validate_model_path(model_path: &str) -> Result<PathBuf, String> {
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

/// Central routing for all STT engines.
async fn transcribe_by_engine(
    engine: &SttEngine,
    api_key: Option<&str>,
    model_path: &str,
    samples: &[f32],
    stt_language: &str,
) -> Result<String, String> {
    match engine {
        SttEngine::OpenAi => {
            transcribe_openai(api_key.unwrap_or(""), model_path, samples, stt_language).await
        }
        SttEngine::LocalWhisper => transcribe_local(model_path, samples, stt_language).await,
        SttEngine::SenseVoice => {
            sherpa::transcribe(
                sherpa::SherpaEngine::SenseVoice,
                model_path,
                samples,
                stt_language,
            )
            .await
        }
        SttEngine::Moonshine => {
            sherpa::transcribe(
                sherpa::SherpaEngine::Moonshine,
                model_path,
                samples,
                stt_language,
            )
            .await
        }
        SttEngine::Qwen3Asr => {
            sherpa::transcribe(
                sherpa::SherpaEngine::Qwen3Asr,
                model_path,
                samples,
                stt_language,
            )
            .await
        }
    }
}

/// Transcribe audio using local whisper.cpp via whisper-rs.
async fn transcribe_local(
    model_path: &str,
    samples: &[f32],
    stt_language: &str,
) -> Result<String, String> {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

    let canonical = validate_model_path(model_path)?;
    match canonical.extension().and_then(|ext| ext.to_str()) {
        Some("bin") => {}
        _ => return Err("Whisper 模型路徑必須指向 .bin 檔案。".into()),
    }
    let model_path = canonical.to_string_lossy().to_string();
    let samples: Vec<f32> = samples.to_vec();
    let stt_language = stt_language.to_string();

    tokio::task::spawn_blocking(move || {
        let build_context = |path: &str| -> Result<Arc<WhisperContext>, String> {
            #[cfg(feature = "local-stt-gpu")]
            let mut context_params = WhisperContextParameters::default();
            #[cfg(not(feature = "local-stt-gpu"))]
            let context_params = WhisperContextParameters::default();
            #[cfg(feature = "local-stt-gpu")]
            {
                context_params.use_gpu(true);
            }
            let ctx = WhisperContext::new_with_params(path, context_params)
                .map_err(|e| format!("Failed to load model: {e}"))?;
            Ok(Arc::new(ctx))
        };

        let ctx = {
            let mut cache = LOCAL_WHISPER_CONTEXT
                .lock()
                .map_err(|e| format!("Local model cache lock poisoned: {e}"))?;
            if let Some(ref cached) = *cache {
                if cached.model_path == model_path {
                    cached.context.clone()
                } else {
                    let loaded = build_context(&model_path)?;
                    *cache = Some(LocalWhisperContextCache {
                        model_path: model_path.clone(),
                        context: loaded.clone(),
                    });
                    loaded
                }
            } else {
                let loaded = build_context(&model_path)?;
                *cache = Some(LocalWhisperContextCache {
                    model_path: model_path.clone(),
                    context: loaded.clone(),
                });
                loaded
            }
        };

        let mut state = ctx
            .create_state()
            .map_err(|e| format!("State error: {e}"))?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        // Force transcription mode (never auto-translate to English).
        params.set_translate(false);
        params.set_language(normalize_stt_language(&stt_language));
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

fn estimate_audio_levels(samples: &[f32]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mut sum_sq = 0.0f64;
    let mut peak = 0.0f32;
    for sample in samples {
        let amp = sample.abs();
        sum_sq += (amp as f64) * (amp as f64);
        if amp > peak {
            peak = amp;
        }
    }
    let rms = (sum_sq / samples.len() as f64).sqrt() as f32;
    (rms, peak)
}

fn is_effective_silence(samples: &[f32]) -> bool {
    if samples.is_empty() {
        return true;
    }
    let (rms, peak) = estimate_audio_levels(samples);
    rms < 0.0025 && peak < 0.015
}

/// Drops transcripts that are nothing but a short bracketed credit or sign-off, which speech
/// models hallucinate on near-silent audio. Any other text is what the user said and is kept.
fn sanitize_transcript_text(text: &str) -> String {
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
const OPENAI_MINI_STT_MODEL: &str = "gpt-4o-mini-transcribe";

fn normalize_openai_stt_model(model: &str) -> Result<&'static str, String> {
    match model.trim() {
        "" | "openai-whisper-api" | "whisper-1" => Ok(DEFAULT_OPENAI_STT_MODEL),
        DEFAULT_OPENAI_STT_MODEL => Ok(DEFAULT_OPENAI_STT_MODEL),
        OPENAI_MINI_STT_MODEL => Ok(OPENAI_MINI_STT_MODEL),
        unsupported => Err(format!("Unsupported OpenAI STT model: {unsupported}")),
    }
}

fn openai_language_field(model: &str) -> &'static str {
    if model == DEFAULT_OPENAI_STT_MODEL {
        "languages[]"
    } else {
        "language"
    }
}

fn parse_openai_transcription_response(body: &str) -> Result<String, String> {
    let parsed: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Failed to parse response: {e}"))?;
    parsed["text"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| format!("Unexpected response format: {body}"))
}

/// The API rejects uploads above 25 MB (about 13 minutes of 16 kHz WAV audio).
const OPENAI_SEGMENT_SECONDS: (usize, usize) = (540, 600);

/// Call the OpenAI transcription API for one final transcript.
async fn transcribe_openai(
    api_key: &str,
    model: &str,
    samples: &[f32],
    stt_language: &str,
) -> Result<String, String> {
    let model = normalize_openai_stt_model(model)?;
    let mut transcript = String::new();
    for segment in sherpa::split_segments(samples, OPENAI_SEGMENT_SECONDS) {
        let text = transcribe_openai_segment(api_key, model, segment, stt_language).await?;
        sherpa::append_segment_text(&mut transcript, text.trim());
    }
    Ok(transcript)
}

async fn transcribe_openai_segment(
    api_key: &str,
    model: &str,
    samples: &[f32],
    stt_language: &str,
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
        .text("model", model.to_string())
        .part("file", part);
    if let Some(language) = normalize_stt_language(stt_language) {
        form = form.text(openai_language_field(model), language.to_string());
    }

    let audio_seconds = samples.len() as u64 / TARGET_SAMPLE_RATE as u64;
    let resp = HTTP_CLIENT
        .post("https://api.openai.com/v1/audio/transcriptions")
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
        return Err(format!("OpenAI transcription error ({}): {}", status, body));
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
    fn openai_stt_legacy_models_upgrade_to_default() {
        for model in ["", "openai-whisper-api", "whisper-1"] {
            assert_eq!(
                normalize_openai_stt_model(model).unwrap(),
                DEFAULT_OPENAI_STT_MODEL
            );
        }
    }

    #[test]
    fn openai_stt_models_are_allowlisted() {
        assert_eq!(
            normalize_openai_stt_model(DEFAULT_OPENAI_STT_MODEL).unwrap(),
            DEFAULT_OPENAI_STT_MODEL
        );
        assert_eq!(
            normalize_openai_stt_model(OPENAI_MINI_STT_MODEL).unwrap(),
            OPENAI_MINI_STT_MODEL
        );
        assert!(normalize_openai_stt_model("unknown-model").is_err());
    }

    #[test]
    fn openai_stt_language_field_matches_model_contract() {
        assert_eq!(
            openai_language_field(DEFAULT_OPENAI_STT_MODEL),
            "languages[]"
        );
        assert_eq!(openai_language_field(OPENAI_MINI_STT_MODEL), "language");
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
