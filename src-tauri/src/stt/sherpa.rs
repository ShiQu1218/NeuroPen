//! Local STT engines that run through the sherpa-onnx runtime: SenseVoice, Moonshine, Qwen3-ASR.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};

use super::{join_terms, validate_model_path, Audio, SttConfig};
use crate::audio_capture::TARGET_SAMPLE_RATE;

/// The exported Qwen3-ASR decoder caps prompt + audio + generated tokens at 512 (about 28 s of
/// audio), so longer recordings are transcribed segment by segment.
const QWEN3_SEGMENT_SECONDS: (usize, usize) = (12, 18);
/// SenseVoice and Moonshine are trained on utterances of up to about 30 s.
const SHORT_UTTERANCE_SEGMENT_SECONDS: (usize, usize) = (20, 28);
const QWEN3_MAX_NEW_TOKENS: i32 = 256;
/// Hotwords share the 512-token decoder context with the audio and the generated text, so
/// keep them to roughly 50 tokens.
const QWEN3_HOTWORDS_MAX_BYTES: usize = 160;
const SPLIT_FRAME_SAMPLES: usize = TARGET_SAMPLE_RATE as usize / 10;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SherpaEngine {
    SenseVoice,
    Moonshine,
    Qwen3Asr,
}

struct RecognizerCache {
    cache_key: String,
    recognizer: OfflineRecognizer,
}

// One loaded model at a time keeps memory bounded; Qwen3-ASR alone holds about 2 GB.
static RECOGNIZER_CACHE: Mutex<Option<RecognizerCache>> = Mutex::new(None);

/// Returns the locked cache holding the model for `config`, loading it first if needed. Blocking:
/// the cache stays locked during the load, so a concurrent caller waits and then reuses it.
fn load_recognizer(
    engine: SherpaEngine,
    config: &OfflineRecognizerConfig,
) -> Result<MutexGuard<'static, Option<RecognizerCache>>, String> {
    let cache_key = format!("{config:?}");
    let mut cache = RECOGNIZER_CACHE
        .lock()
        .map_err(|e| format!("{engine:?} recognizer cache lock poisoned: {e}"))?;
    if cache.as_ref().map(|cached| cached.cache_key.as_str()) != Some(cache_key.as_str()) {
        // Drop the previous model before loading the next one to avoid holding both.
        *cache = None;
        let recognizer = OfflineRecognizer::create(config)
            .ok_or_else(|| format!("Failed to load the {engine:?} model."))?;
        *cache = Some(RecognizerCache {
            cache_key,
            recognizer,
        });
    }
    Ok(cache)
}

pub(super) async fn warm_up(engine: SherpaEngine, config: SttConfig) {
    let _ = tokio::task::spawn_blocking(move || {
        load_recognizer(engine, &build_config(engine, &config)?).map(drop)
    })
    .await;
}

pub(super) async fn transcribe(
    engine: SherpaEngine,
    config: &SttConfig,
    samples: Audio,
) -> Result<String, String> {
    let config = build_config(engine, config)?;

    tokio::task::spawn_blocking(move || {
        if samples.is_empty() {
            return Ok(String::new());
        }

        let cache = load_recognizer(engine, &config)?;
        let recognizer = &cache
            .as_ref()
            .ok_or("Recognizer cache not initialized")?
            .recognizer;

        let segment_seconds = match engine {
            SherpaEngine::Qwen3Asr => QWEN3_SEGMENT_SECONDS,
            SherpaEngine::SenseVoice | SherpaEngine::Moonshine => SHORT_UTTERANCE_SEGMENT_SECONDS,
        };
        let mut transcript = String::new();
        for segment in split_segments(&samples, segment_seconds) {
            let stream = recognizer.create_stream();
            stream.accept_waveform(TARGET_SAMPLE_RATE as i32, segment);
            recognizer.decode(&stream);
            let result = stream
                .get_result()
                .ok_or_else(|| format!("{engine:?} returned no result."))?;
            append_segment_text(&mut transcript, result.text.trim());
        }
        Ok(transcript)
    })
    .await
    .map_err(|e| format!("{engine:?} blocking task panicked: {e}"))?
}

fn build_config(engine: SherpaEngine, stt: &SttConfig) -> Result<OfflineRecognizerConfig, String> {
    let canonical = strip_verbatim_prefix(validate_model_path(&stt.model_path)?);
    let dir = if canonical.is_dir() {
        canonical.clone()
    } else {
        canonical
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("Cannot determine the {engine:?} model directory."))?
    };
    let file = |candidates: &[&str]| -> Result<Option<String>, String> {
        candidates
            .iter()
            .map(|name| dir.join(name))
            .find(|path| path.is_file())
            .map(|path| Some(path.to_string_lossy().to_string()))
            .ok_or_else(|| format!("{engine:?} model file is missing: {}", candidates[0]))
    };

    let mut config = OfflineRecognizerConfig::default();
    let model = &mut config.model_config;
    model.num_threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 4) as i32)
        .unwrap_or(2);
    match engine {
        SherpaEngine::SenseVoice => {
            model.sense_voice.model = if canonical.is_file() {
                Some(canonical.to_string_lossy().to_string())
            } else {
                file(&["model.int8.onnx", "model.onnx"])?
            };
            model.sense_voice.language = Some(sensevoice_language(&stt.language).to_string());
            model.sense_voice.use_itn = true;
            model.tokens = file(&["tokens.txt"])?;
        }
        SherpaEngine::Moonshine => {
            model.moonshine.preprocessor = file(&["preprocess.onnx"])?;
            model.moonshine.encoder = file(&["encode.int8.onnx", "encode.onnx"])?;
            model.moonshine.uncached_decoder =
                file(&["uncached_decode.int8.onnx", "uncached_decode.onnx"])?;
            model.moonshine.cached_decoder =
                file(&["cached_decode.int8.onnx", "cached_decode.onnx"])?;
            model.tokens = file(&["tokens.txt"])?;
        }
        SherpaEngine::Qwen3Asr => {
            model.qwen3_asr.conv_frontend = file(&["conv_frontend.onnx"])?;
            model.qwen3_asr.encoder = file(&["encoder.int8.onnx"])?;
            model.qwen3_asr.decoder = file(&["decoder.int8.onnx"])?;
            for name in ["vocab.json", "merges.txt", "tokenizer_config.json"] {
                file(&[&format!("tokenizer/{name}")])?;
            }
            model.qwen3_asr.tokenizer = Some(dir.join("tokenizer").to_string_lossy().to_string());
            model.qwen3_asr.max_new_tokens = QWEN3_MAX_NEW_TOKENS;
            model.qwen3_asr.hotwords = qwen3_hotwords(&stt.vocabulary);
        }
    }
    Ok(config)
}

/// sherpa-onnx splits hotwords at ASCII commas, so one inside a term becomes a space.
fn qwen3_hotwords(vocabulary: &[String]) -> Option<String> {
    let terms: Vec<String> = vocabulary
        .iter()
        .map(|term| term.replace(',', " "))
        .collect();
    join_terms(&terms, ",", QWEN3_HOTWORDS_MAX_BYTES)
}

fn sensevoice_language(stt_language: &str) -> &'static str {
    match stt_language.trim().to_lowercase().as_str() {
        "zh" => "zh",
        "en" => "en",
        "ja" => "ja",
        "ko" => "ko",
        "yue" => "yue",
        _ => "auto",
    }
}

/// sherpa-onnx appends `/`-separated names to the paths it receives, which Windows rejects inside
/// `\\?\` verbatim paths produced by `canonicalize`.
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(plain) if !plain.starts_with(r"UNC\") => PathBuf::from(plain),
        _ => path,
    }
}

/// Splits audio into segments no longer than the maximum, cutting at the quietest
/// 100 ms frame between the minimum and maximum segment length to avoid splitting words.
pub(super) fn split_segments(
    samples: &[f32],
    (min_seconds, max_seconds): (usize, usize),
) -> Vec<&[f32]> {
    let max_len = max_seconds * TARGET_SAMPLE_RATE as usize;
    let min_len = min_seconds * TARGET_SAMPLE_RATE as usize;
    let mut segments = Vec::new();
    let mut rest = samples;
    while rest.len() > max_len {
        let split_at = (min_len..max_len - SPLIT_FRAME_SAMPLES)
            .step_by(SPLIT_FRAME_SAMPLES)
            .min_by(|&a, &b| {
                frame_energy(&rest[a..a + SPLIT_FRAME_SAMPLES])
                    .total_cmp(&frame_energy(&rest[b..b + SPLIT_FRAME_SAMPLES]))
            })
            .map_or(max_len, |frame_start| frame_start + SPLIT_FRAME_SAMPLES / 2);
        let (head, tail) = rest.split_at(split_at);
        segments.push(head);
        rest = tail;
    }
    segments.push(rest);
    segments
}

fn frame_energy(frame: &[f32]) -> f32 {
    frame.iter().map(|sample| sample * sample).sum()
}

/// Chinese and Japanese segments join directly; Latin-script segments need a separating space.
pub(super) fn append_segment_text(transcript: &mut String, text: &str) {
    let needs_space = matches!(
        (transcript.chars().last(), text.chars().next()),
        (Some(prev), Some(next)) if prev.is_ascii_graphic() && next.is_ascii_alphanumeric()
    );
    if needs_space {
        transcript.push(' ');
    }
    transcript.push_str(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = TARGET_SAMPLE_RATE as usize;

    /// Run with: NEUROPEN_SHERPA_ENGINE=senseVoice|moonshine|qwen3Asr
    /// NEUROPEN_SHERPA_MODEL_DIR=<model dir> NEUROPEN_SHERPA_WAV=<16 kHz wav>
    /// cargo test sherpa_transcribes_real_audio -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "requires a downloaded model"]
    async fn sherpa_transcribes_real_audio() {
        let engine = match std::env::var("NEUROPEN_SHERPA_ENGINE").as_deref() {
            Ok("senseVoice") => SherpaEngine::SenseVoice,
            Ok("moonshine") => SherpaEngine::Moonshine,
            _ => SherpaEngine::Qwen3Asr,
        };
        let dir = std::env::var("NEUROPEN_SHERPA_MODEL_DIR").expect("NEUROPEN_SHERPA_MODEL_DIR");
        let wav = std::env::var("NEUROPEN_SHERPA_WAV").expect("NEUROPEN_SHERPA_WAV");
        let wave = sherpa_onnx::Wave::read(&wav).expect("read wav");
        assert_eq!(wave.sample_rate(), TARGET_SAMPLE_RATE as i32);

        let config = SttConfig {
            engine: super::super::SttEngine::Qwen3Asr,
            model_path: dir,
            language: "auto".to_string(),
            vocabulary: Vec::new(),
        };
        let audio = std::sync::Arc::new(wave.samples().to_vec());
        let text = transcribe(engine, &config, audio)
            .await
            .expect("transcribe");

        println!("{text}");
        assert!(!text.is_empty());
    }

    #[test]
    fn sensevoice_language_maps_known_codes_and_defaults_to_auto() {
        assert_eq!(sensevoice_language(" ZH "), "zh");
        assert_eq!(sensevoice_language("yue"), "yue");
        assert_eq!(sensevoice_language("zh-tw"), "auto");
        assert_eq!(sensevoice_language(""), "auto");
    }

    #[test]
    fn a_comma_inside_a_term_does_not_split_the_hotword() {
        let vocabulary = ["Acme,Inc".to_string(), "Tauri".to_string()];
        assert_eq!(qwen3_hotwords(&vocabulary).unwrap(), "Acme Inc,Tauri");
    }

    #[test]
    fn verbatim_prefix_is_removed_except_for_unc_paths() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\models\qwen3")),
            PathBuf::from(r"C:\models\qwen3")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
    }

    #[test]
    fn segment_text_joins_cjk_directly_and_latin_with_space() {
        let mut transcript = String::new();
        append_segment_text(&mut transcript, "你好。");
        append_segment_text(&mut transcript, "世界");
        assert_eq!(transcript, "你好。世界");

        let mut transcript = String::from("Hello there.");
        append_segment_text(&mut transcript, "General Kenobi.");
        assert_eq!(transcript, "Hello there. General Kenobi.");
    }

    #[test]
    fn short_audio_stays_one_segment() {
        let samples = vec![0.5; 10 * RATE];
        assert_eq!(split_segments(&samples, QWEN3_SEGMENT_SECONDS).len(), 1);
    }

    #[test]
    fn long_audio_splits_at_quietest_frame_and_keeps_every_sample() {
        let mut samples = vec![0.5; 40 * RATE];
        let silence_start = 15 * RATE;
        samples[silence_start..silence_start + SPLIT_FRAME_SAMPLES].fill(0.0);

        let segments = split_segments(&samples, QWEN3_SEGMENT_SECONDS);

        assert_eq!(segments[0].len(), silence_start + SPLIT_FRAME_SAMPLES / 2);
        assert!(segments
            .iter()
            .all(|segment| segment.len() <= QWEN3_SEGMENT_SECONDS.1 * RATE));
        assert_eq!(
            segments.iter().map(|segment| segment.len()).sum::<usize>(),
            samples.len()
        );
    }
}
