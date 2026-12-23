//! Microphone audio capture via cpal.
//!
//! Phase 2.1 implementation:
//! - Opens the system default audio input device
//! - Captures audio resampled to 16 kHz mono f32 (Whisper's expected format)
//! - Buffers the whole recording in memory for the STT consumer
//! - Provides start/stop controls with thread-safe state management

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Whisper expects 16 kHz mono f32 samples.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Audio below both thresholds counts as silence.
const SILENCE_RMS: f32 = 0.0025;
const SILENCE_PEAK: f32 = 0.015;
/// Live levels below this value mean silence; the frontend relies on the same number.
const SILENT_LEVEL: f32 = 0.05;
/// Loudness that fills the level meter; normal speech sits around -35 to -20 dBFS.
const FULL_SCALE_DB: f32 = -12.0;

static SELECTED_INPUT_DEVICE: Mutex<String> = Mutex::new(String::new());

/// Handle returned by `start()`. Dropping it stops the capture.
///
/// cpal's `Stream` is `!Send` on some platforms, so we wrap it
/// in an `UnsafeStreamHolder` and only access it on the thread
/// that created it (the stop just drops it).
pub struct CaptureHandle {
    /// The cpal stream kept alive inside a wrapper.
    _stream: UnsafeStreamHolder,
    /// All samples captured so far (about 230 MB per hour of recording).
    samples: Arc<Mutex<Vec<f32>>>,
    /// Flag: true while recording.
    recording: Arc<AtomicBool>,
    /// Loudest level (f32 bits) since the meter was last read.
    level: Arc<AtomicU32>,
}

// cpal::Stream is !Send on Windows (WASAPI), but we only ever
// create and drop the stream on the same thread. The Mutex<Option>
// in stt.rs requires Send. This is safe because:
// - start() creates the stream on the calling thread
// - stop() drops it (CaptureHandle moved into stop, so the stream is dropped)
// - We never access the stream from another thread
struct UnsafeStreamHolder {
    _stream: cpal::Stream,
}

impl UnsafeStreamHolder {
    fn new(stream: cpal::Stream) -> Self {
        Self { _stream: stream }
    }
}

unsafe impl Send for UnsafeStreamHolder {}

impl CaptureHandle {
    /// Returns true if the capture is still active.
    pub fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Relaxed)
    }

    /// Returns a reader for the live 0..1 input level that yields `None` once capture ends.
    pub fn level_reader(&self) -> impl Fn() -> Option<f32> + Send + 'static {
        let recording = self.recording.clone();
        let level = self.level.clone();
        move || {
            recording
                .load(Ordering::Relaxed)
                .then(|| f32::from_bits(level.swap(0, Ordering::Relaxed)))
        }
    }

    /// The growing sample buffer, for consumers that read it during the recording. Lock it only
    /// briefly: the audio callback appends to it.
    pub fn sample_buffer(&self) -> Arc<Mutex<Vec<f32>>> {
        self.samples.clone()
    }

    /// Stop recording, release the audio stream, and return the captured samples.
    pub fn stop(self) -> Vec<f32> {
        self.recording.store(false, Ordering::SeqCst);
        // `_stream` is dropped here, which stops the cpal stream.
        println!("[audio_capture] Stopped");
        let mut samples = self
            .samples
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::mem::take(&mut *samples)
    }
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

pub fn is_effective_silence(samples: &[f32]) -> bool {
    let (rms, peak) = estimate_audio_levels(samples);
    rms < SILENCE_RMS && peak < SILENCE_PEAK
}

/// Maps loudness (decibels, as perceived) to 0..1, with the silence threshold at `SILENT_LEVEL`.
fn input_level(samples: &[f32]) -> f32 {
    let (rms, peak) = estimate_audio_levels(samples);
    let floor_db = 20.0 * SILENCE_RMS.log10();
    let db = 20.0 * rms.max(f32::MIN_POSITIVE).log10();
    let level = SILENT_LEVEL + (db - floor_db) / (FULL_SCALE_DB - floor_db) * (1.0 - SILENT_LEVEL);
    // A sharp sound with a low average is not silence either.
    let minimum = if peak < SILENCE_PEAK {
        0.0
    } else {
        SILENT_LEVEL
    };
    level.clamp(minimum, 1.0)
}

/// Linearly resample a chunk from `src_rate` → `TARGET_SAMPLE_RATE`.
/// Simple linear interpolation — good enough for speech.
fn resample(input: &[f32], src_rate: u32) -> Vec<f32> {
    if src_rate == TARGET_SAMPLE_RATE {
        return input.to_vec();
    }
    let ratio = src_rate as f64 / TARGET_SAMPLE_RATE as f64;
    let out_len = (input.len() as f64 / ratio).ceil() as usize;
    let mut output = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_idx = i as f64 * ratio;
        let idx0 = src_idx.floor() as usize;
        let idx1 = (idx0 + 1).min(input.len().saturating_sub(1));
        let frac = (src_idx - idx0 as f64) as f32;
        let sample = input[idx0] * (1.0 - frac) + input[idx1] * frac;
        output.push(sample);
    }
    output
}

/// Down-mix interleaved multi-channel audio to mono by averaging channels.
fn downmix_to_mono(input: &[f32], channels: u16) -> Vec<f32> {
    if channels == 1 {
        return input.to_vec();
    }
    let ch = channels as usize;
    input
        .chunks_exact(ch)
        .map(|frame| frame.iter().sum::<f32>() / ch as f32)
        .collect()
}

/// Convert one device buffer to 16 kHz mono and append it to the recording.
fn push_f32_samples(
    raw: &[f32],
    src_channels: u16,
    src_rate: u32,
    recording: &AtomicBool,
    samples: &Mutex<Vec<f32>>,
    level: &AtomicU32,
) {
    if !recording.load(Ordering::Relaxed) {
        return;
    }
    let mono = downmix_to_mono(raw, src_channels);
    let resampled = resample(&mono, src_rate);
    // Non-negative floats order the same way as their bit patterns.
    level.fetch_max(input_level(&resampled).to_bits(), Ordering::Relaxed);
    if let Ok(mut samples) = samples.lock() {
        samples.extend_from_slice(&resampled);
    }
}

/// Start capturing audio from the default input device.
///
/// Returns a `CaptureHandle` whose `stop()` ends the capture and returns the audio.
///
/// # Errors
/// Returns a descriptive string if the audio device cannot be opened.
pub fn start() -> Result<CaptureHandle, String> {
    let host = cpal::default_host();
    let selected_name = SELECTED_INPUT_DEVICE
        .lock()
        .map(|name| name.clone())
        .unwrap_or_default();
    let device = if selected_name.trim().is_empty() {
        host.default_input_device()
    } else {
        host.input_devices()
            .ok()
            .and_then(|mut devices| {
                devices.find(|d| d.name().map(|name| name == selected_name).unwrap_or(false))
            })
            .or_else(|| host.default_input_device())
    }
    .ok_or_else(|| "No audio input device found".to_string())?;

    let device_name = device.name().unwrap_or_else(|_| "unknown".into());
    println!("[audio_capture] Using input device: {device_name}");

    let supported_config = device
        .default_input_config()
        .map_err(|e| format!("Failed to get default input config: {e}"))?;

    let sample_format = supported_config.sample_format();
    let config: cpal::StreamConfig = supported_config.into();

    let src_rate = config.sample_rate.0;
    let src_channels = config.channels;
    println!(
        "[audio_capture] Device config: {}Hz, {} ch, {:?}",
        src_rate, src_channels, sample_format
    );

    let samples = Arc::new(Mutex::new(Vec::new()));
    let recording = Arc::new(AtomicBool::new(true));
    let level = Arc::new(AtomicU32::new(0));

    let err_fn = |err: cpal::StreamError| {
        eprintln!("[audio_capture] Stream error: {err}");
    };

    let stream = match sample_format {
        SampleFormat::F32 => {
            let samples = samples.clone();
            let rec = recording.clone();
            let level = level.clone();
            device
                .build_input_stream(
                    &config,
                    move |data: &[f32], _: &cpal::InputCallbackInfo| {
                        push_f32_samples(data, src_channels, src_rate, &rec, &samples, &level);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Failed to build f32 input stream: {e}"))?
        }
        SampleFormat::I16 => {
            let samples = samples.clone();
            let rec = recording.clone();
            let level = level.clone();
            device
                .build_input_stream(
                    &config,
                    move |data: &[i16], _: &cpal::InputCallbackInfo| {
                        let f32_data: Vec<f32> =
                            data.iter().map(|&s| s as f32 / i16::MAX as f32).collect();
                        push_f32_samples(&f32_data, src_channels, src_rate, &rec, &samples, &level);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Failed to build i16 input stream: {e}"))?
        }
        SampleFormat::U16 => {
            let samples = samples.clone();
            let rec = recording.clone();
            let level = level.clone();
            device
                .build_input_stream(
                    &config,
                    move |data: &[u16], _: &cpal::InputCallbackInfo| {
                        let f32_data: Vec<f32> = data
                            .iter()
                            .map(|&s| (s as f32 / u16::MAX as f32) * 2.0 - 1.0)
                            .collect();
                        push_f32_samples(&f32_data, src_channels, src_rate, &rec, &samples, &level);
                    },
                    err_fn,
                    None,
                )
                .map_err(|e| format!("Failed to build u16 input stream: {e}"))?
        }
        _ => {
            return Err(format!("Unsupported sample format: {sample_format:?}"));
        }
    };

    stream
        .play()
        .map_err(|e| format!("Failed to start audio stream: {e}"))?;

    println!("[audio_capture] Recording started");

    Ok(CaptureHandle {
        _stream: UnsafeStreamHolder::new(stream),
        samples,
        recording,
        level,
    })
}

/// List available audio input devices (for settings UI).
pub fn list_input_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.input_devices()
        .map(|devices| devices.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default()
}

pub fn set_input_device(name: String) {
    if let Ok(mut selected) = SELECTED_INPUT_DEVICE.lock() {
        *selected = name.trim().to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_is_silent_exactly_when_the_audio_is_effective_silence() {
        for amplitude in [0.0, 0.0001, 0.002, 0.003, 0.02, 0.1, 1.0] {
            let samples = vec![amplitude; 160];
            assert_eq!(
                input_level(&samples) < SILENT_LEVEL,
                is_effective_silence(&samples),
                "amplitude {amplitude}"
            );
        }
        let mut click = vec![0.0; 1600];
        click[0] = 0.02;
        assert!(input_level(&click) >= SILENT_LEVEL);
        assert_eq!(input_level(&[0.0; 160]), 0.0);
        assert!(input_level(&[0.05; 160]) > 0.5);
        assert_eq!(input_level(&[1.0; 160]), 1.0);
    }

    #[test]
    fn recordings_longer_than_thirty_seconds_are_kept_completely() {
        let samples = Mutex::new(Vec::new());
        let recording = AtomicBool::new(true);
        let one_second_stereo = vec![0.25; 48_000 * 2];

        let level = AtomicU32::new(0);
        for _ in 0..40 {
            push_f32_samples(&one_second_stereo, 2, 48_000, &recording, &samples, &level);
        }

        assert_eq!(
            samples.lock().unwrap().len(),
            40 * TARGET_SAMPLE_RATE as usize
        );
    }
}
