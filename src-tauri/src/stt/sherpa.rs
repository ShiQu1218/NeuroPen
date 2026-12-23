//! Local STT engines that run through the sherpa-onnx runtime: SenseVoice, Moonshine, Qwen3-ASR.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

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
const LIVE_POLL_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SherpaEngine {
    SenseVoice,
    Moonshine,
    Qwen3Asr,
}

impl SherpaEngine {
    fn segment_seconds(self) -> (usize, usize) {
        match self {
            Self::Qwen3Asr => QWEN3_SEGMENT_SECONDS,
            Self::SenseVoice | Self::Moonshine => SHORT_UTTERANCE_SEGMENT_SECONDS,
        }
    }
}

/// Text of the leading segments of a recording and the number of samples they cover.
#[derive(Default)]
struct Progress {
    text: String,
    consumed: usize,
}

/// Transcription of the completed segments of a running recording. Dropping it cancels the
/// worker, which then exits after at most the segment it is decoding.
pub(super) struct LiveTranscription {
    stop: Sender<()>,
    worker: JoinHandle<Option<Progress>>,
}

impl LiveTranscription {
    /// Blocks until the segment being decoded is done. `None` if any segment failed.
    fn finish(self) -> Option<Progress> {
        drop(self.stop);
        self.worker.join().ok().flatten()
    }
}

pub(super) fn start_live(
    engine: SherpaEngine,
    config: SttConfig,
    samples: Arc<Mutex<Vec<f32>>>,
) -> LiveTranscription {
    spawn_live(
        samples,
        engine.segment_seconds(),
        move |segment, cancelled| {
            decode_segment(engine, &build_config(engine, &config)?, segment, cancelled)
        },
    )
}

fn spawn_live(
    samples: Arc<Mutex<Vec<f32>>>,
    segment_seconds: (usize, usize),
    mut decode: impl FnMut(&[f32], &dyn Fn() -> bool) -> Result<Option<String>, String> + Send + 'static,
) -> LiveTranscription {
    let (stop, stopped) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let max_len = segment_seconds.1 * TARGET_SAMPLE_RATE as usize;
        let mut progress = Progress::default();
        // Own copy of the unprocessed audio, so decoding never holds the capture lock.
        let mut pending = Vec::new();
        let mut wait = Duration::ZERO;
        while stopped.recv_timeout(wait) == Err(RecvTimeoutError::Timeout) {
            {
                let buffer = samples.lock().ok()?;
                // The buffer is emptied when the recording stops.
                if let Some(new) = buffer.get(progress.consumed + pending.len()..) {
                    let missing = (max_len + 1).saturating_sub(pending.len());
                    pending.extend_from_slice(&new[..new.len().min(missing)]);
                }
            }
            if pending.len() <= max_len {
                wait = LIVE_POLL_INTERVAL;
                continue;
            }
            // The first cut depends only on the first `max_len` samples, so it is final now.
            let segment = split_segments(&pending, segment_seconds)[0];
            let length = segment.len();
            let cancelled = || stopped.try_recv() == Err(TryRecvError::Disconnected);
            let Some(text) = decode(segment, &cancelled).ok()? else {
                break;
            };
            append_segment_text(&mut progress.text, text.trim());
            progress.consumed += length;
            pending.drain(..length);
            wait = Duration::ZERO;
        }
        Some(progress)
    });
    LiveTranscription { stop, worker }
}

/// Locks the recognizer cache for this one segment only.
fn decode_segment(
    engine: SherpaEngine,
    config: &OfflineRecognizerConfig,
    segment: &[f32],
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<String>, String> {
    let Some(cache) = load_recognizer(engine, config, cancelled)? else {
        return Ok(None);
    };
    let recognizer = &cache
        .as_ref()
        .ok_or("Recognizer cache not initialized")?
        .recognizer;
    let stream = recognizer.create_stream();
    stream.accept_waveform(TARGET_SAMPLE_RATE as i32, segment);
    recognizer.decode(&stream);
    let result = stream
        .get_result()
        .ok_or_else(|| format!("{engine:?} returned no result."))?;
    Ok(Some(result.text))
}

/// Transcribes whatever `live` has not covered, or everything without a usable live result.
fn transcribe_rest(
    samples: &[f32],
    segment_seconds: (usize, usize),
    live: Option<LiveTranscription>,
    mut decode: impl FnMut(&[f32]) -> Result<String, String>,
) -> Result<String, String> {
    let mut progress = live.and_then(LiveTranscription::finish).unwrap_or_default();
    for segment in split_segments(&samples[progress.consumed..], segment_seconds) {
        append_segment_text(&mut progress.text, decode(segment)?.trim());
    }
    Ok(progress.text)
}

struct RecognizerCache {
    cache_key: String,
    recognizer: OfflineRecognizer,
}

// One loaded model at a time keeps memory bounded; Qwen3-ASR alone holds about 2 GB.
static RECOGNIZER_CACHE: Mutex<Option<RecognizerCache>> = Mutex::new(None);

/// Returns the locked cache holding the model for `config`, loading it first if needed. Blocking:
/// the cache stays locked during the load, so a concurrent caller waits and then reuses it.
/// `None` if `cancelled` once the lock is held, so an abandoned worker never loads or decodes.
fn load_recognizer(
    engine: SherpaEngine,
    config: &OfflineRecognizerConfig,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<MutexGuard<'static, Option<RecognizerCache>>>, String> {
    let cache_key = format!("{config:?}");
    // After a panic in native code the model may be unusable, so it is loaded again.
    let mut cache = RECOGNIZER_CACHE.lock().unwrap_or_else(|poisoned| {
        RECOGNIZER_CACHE.clear_poison();
        let mut cache = poisoned.into_inner();
        *cache = None;
        cache
    });
    if cancelled() {
        return Ok(None);
    }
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
    Ok(Some(cache))
}

pub(super) async fn warm_up(engine: SherpaEngine, config: SttConfig) {
    let _ = tokio::task::spawn_blocking(move || {
        load_recognizer(engine, &build_config(engine, &config)?, &|| false).map(drop)
    })
    .await;
}

pub(super) async fn transcribe(
    engine: SherpaEngine,
    config: &SttConfig,
    samples: Audio,
    live: Option<LiveTranscription>,
) -> Result<String, String> {
    let config = build_config(engine, config)?;

    tokio::task::spawn_blocking(move || {
        if samples.is_empty() {
            return Ok(String::new());
        }
        transcribe_rest(&samples, engine.segment_seconds(), live, |segment| {
            // Never cancelled, so there is always a text.
            decode_segment(engine, &config, segment, &|| false).map(Option::unwrap_or_default)
        })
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
        let text = transcribe(engine, &config, audio, None)
            .await
            .expect("transcribe");

        println!("{text}");
        assert!(!text.is_empty());
    }

    /// Same variables as `sherpa_transcribes_real_audio`. Feeds the audio in real time, then
    /// compares the wait after stop with and without the live worker.
    #[tokio::test]
    #[ignore = "requires a downloaded model"]
    async fn live_transcription_shortens_the_wait_after_stop() {
        use std::time::Instant;

        let engine = match std::env::var("NEUROPEN_SHERPA_ENGINE").as_deref() {
            Ok("senseVoice") => SherpaEngine::SenseVoice,
            Ok("moonshine") => SherpaEngine::Moonshine,
            _ => SherpaEngine::Qwen3Asr,
        };
        let dir = std::env::var("NEUROPEN_SHERPA_MODEL_DIR").expect("NEUROPEN_SHERPA_MODEL_DIR");
        let wav = std::env::var("NEUROPEN_SHERPA_WAV").expect("NEUROPEN_SHERPA_WAV");
        let wave = sherpa_onnx::Wave::read(&wav).expect("read wav");
        assert_eq!(wave.sample_rate(), TARGET_SAMPLE_RATE as i32);
        let audio = Arc::new(wave.samples().to_vec());
        let config = SttConfig {
            engine: super::super::SttEngine::Qwen3Asr,
            model_path: dir,
            language: "auto".to_string(),
            vocabulary: Vec::new(),
        };
        warm_up(engine, config.clone()).await;

        let buffer = Arc::new(Mutex::new(Vec::new()));
        let native = build_config(engine, &config).expect("config");
        let live = spawn_live(
            buffer.clone(),
            engine.segment_seconds(),
            move |segment, stop| {
                let start = Instant::now();
                let text = decode_segment(engine, &native, segment, stop);
                println!(
                    "live segment: {:.1}s of audio decoded in {:.2}s",
                    segment.len() as f32 / RATE as f32,
                    start.elapsed().as_secs_f32()
                );
                text
            },
        );
        let feed = Instant::now();
        for (index, chunk) in audio.chunks(RATE / 10).enumerate() {
            buffer.lock().unwrap().extend_from_slice(chunk);
            let due = Duration::from_millis(100) * (index as u32 + 1);
            std::thread::sleep(due.saturating_sub(feed.elapsed()));
        }

        let start = Instant::now();
        let live_text = transcribe(engine, &config, audio.clone(), Some(live))
            .await
            .expect("live");
        let live_wait = start.elapsed();
        let start = Instant::now();
        let batch_text = transcribe(engine, &config, audio.clone(), None)
            .await
            .expect("batch");
        println!(
            "audio {:.1}s, wait after stop: batch {:.2}s, live {:.2}s",
            audio.len() as f32 / RATE as f32,
            start.elapsed().as_secs_f32(),
            live_wait.as_secs_f32()
        );
        println!("batch: {batch_text}\nlive:  {live_text}");
        assert_eq!(live_text, batch_text);
    }

    /// Pseudo speech with pauses at irregular places, so every cut position matters.
    fn uneven_audio(length: usize) -> Vec<f32> {
        (0..length)
            .map(|i| {
                let frame = i / SPLIT_FRAME_SAMPLES;
                0.01 + ((frame * 7919) % 101) as f32 / 200.0
            })
            .collect()
    }

    /// Stands in for a model: the text identifies the exact samples of a segment.
    fn fingerprint(segment: &[f32]) -> String {
        let sum: f64 = segment.iter().map(|&sample| sample as f64).sum();
        format!("[{}:{sum}]", segment.len())
    }

    #[test]
    fn live_and_batch_transcribe_the_same_segments() {
        let max_len = QWEN3_SEGMENT_SECONDS.1 * RATE;
        let decode = |s: &[f32]| Ok(fingerprint(s));
        for length in [max_len, max_len + 1, 2 * max_len + 1, 100 * RATE] {
            let audio = uneven_audio(length);
            let batch = transcribe_rest(&audio, QWEN3_SEGMENT_SECONDS, None, decode).unwrap();
            let full_segments = split_segments(&audio, QWEN3_SEGMENT_SECONDS).len() - 1;

            let buffer = Arc::new(Mutex::new(Vec::new()));
            let (decoded, was_decoded) = mpsc::channel();
            let live = spawn_live(buffer.clone(), QWEN3_SEGMENT_SECONDS, move |segment, _| {
                let _ = decoded.send(());
                Ok(Some(fingerprint(segment)))
            });
            // Up to `max_len` samples the first cut is not known yet.
            let (first, rest) = audio.split_at(max_len);
            buffer.lock().unwrap().extend_from_slice(first);
            assert!(was_decoded.recv_timeout(2 * LIVE_POLL_INTERVAL).is_err());
            let (one, rest) = rest.split_at(rest.len().min(1));
            for chunk in std::iter::once(one).chain(rest.chunks(RATE * 7 + 13)) {
                buffer.lock().unwrap().extend_from_slice(chunk);
            }
            for _ in 0..full_segments {
                was_decoded.recv_timeout(Duration::from_secs(10)).unwrap();
            }
            // Stopping empties the buffer before the tail is transcribed.
            buffer.lock().unwrap().clear();
            let mut tail_segments = 0;
            let text = transcribe_rest(&audio, QWEN3_SEGMENT_SECONDS, Some(live), |segment| {
                tail_segments += 1;
                decode(segment)
            })
            .unwrap();

            assert_eq!(text, batch, "length {length}");
            assert_eq!(tail_segments, 1, "length {length}");
        }
    }

    #[test]
    fn a_cancelled_caller_skips_the_model_even_after_a_panic_poisoned_the_cache() {
        let panicked = std::thread::spawn(|| {
            let _cache = RECOGNIZER_CACHE.lock();
            panic!("poison the cache lock");
        })
        .join();
        assert!(panicked.is_err());

        // An empty config cannot be loaded, so `Ok(None)` means no load was attempted.
        let config = OfflineRecognizerConfig::default();
        let cache = load_recognizer(SherpaEngine::Qwen3Asr, &config, &|| true);
        assert!(matches!(cache, Ok(None)));
        drop(cache);
        assert!(!RECOGNIZER_CACHE.is_poisoned());
    }

    #[test]
    fn a_failed_live_segment_falls_back_to_the_whole_recording() {
        let audio = uneven_audio(40 * RATE);
        let (decoded, was_decoded) = mpsc::channel();
        let buffer = Arc::new(Mutex::new(audio.clone()));
        let mut calls = 0;
        let live = spawn_live(buffer, QWEN3_SEGMENT_SECONDS, move |_, _| {
            calls += 1;
            let _ = decoded.send(());
            if calls == 1 {
                Ok(Some("partial".into()))
            } else {
                Err("boom".into())
            }
        });
        for _ in 0..2 {
            was_decoded.recv_timeout(Duration::from_secs(10)).unwrap();
        }

        let decode = |s: &[f32]| Ok(fingerprint(s));
        assert_eq!(
            transcribe_rest(&audio, QWEN3_SEGMENT_SECONDS, Some(live), decode),
            transcribe_rest(&audio, QWEN3_SEGMENT_SECONDS, None, decode)
        );
    }

    #[test]
    fn dropping_a_live_transcription_ends_the_worker() {
        let buffer = Arc::new(Mutex::new(uneven_audio(RATE)));
        let live = spawn_live(buffer.clone(), QWEN3_SEGMENT_SECONDS, |_, _| Ok(None));
        let LiveTranscription { stop, worker } = live;
        drop(stop);

        assert_eq!(worker.join().unwrap().unwrap().consumed, 0);
        assert_eq!(Arc::strong_count(&buffer), 1);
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
