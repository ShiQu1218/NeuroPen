//! Streaming audio decoding through Windows Media Foundation.

use super::JobError;
use crate::audio_capture::TARGET_SAMPLE_RATE;
use std::path::Path;
use windows::core::{w, HSTRING};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Variant::VT_UI8;

const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn decode_error(error: windows::core::Error) -> JobError {
    JobError::new("decode", error.message())
}

fn unsupported(error: windows::core::Error) -> JobError {
    JobError::new("unsupported", error.message())
}

/// The DLLs are delay-loaded (see build.rs), so calling into a missing one would crash. A loaded
/// library stays loaded, and the delay loader then resolves to it.
fn require_media_foundation() -> Result<(), JobError> {
    for dll in [w!("mfplat.dll"), w!("mfreadwrite.dll")] {
        unsafe { LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|e| JobError::new("noMediaFoundation", e.message()))?;
    }
    Ok(())
}

/// Balances COM and Media Foundation startup on the current thread.
struct Runtime {
    uninitialize_com: bool,
}

impl Runtime {
    fn start() -> Result<Self, JobError> {
        require_media_foundation()?;
        // Fails only when the thread already uses another apartment model, which works too.
        let uninitialize_com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        if let Err(error) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) } {
            if uninitialize_com {
                unsafe { CoUninitialize() };
            }
            return Err(decode_error(error));
        }
        Ok(Self { uninitialize_com })
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            if self.uninitialize_com {
                CoUninitialize();
            }
        }
    }
}

pub(super) struct AudioDecoder {
    // Declared before `_runtime` so it is released first.
    reader: IMFSourceReader,
    _runtime: Runtime,
}

impl AudioDecoder {
    pub(super) fn open(path: &Path) -> Result<Self, JobError> {
        let runtime = Runtime::start()?;
        let reader = unsafe { MFCreateSourceReaderFromURL(&HSTRING::from(path), None) }
            .map_err(unsupported)?;
        unsafe {
            if reader.GetNativeMediaType(AUDIO, 0).is_err() {
                return Err(JobError::new("noAudio", ""));
            }
            reader
                .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
                .map_err(decode_error)?;
            reader
                .SetStreamSelection(AUDIO, true)
                .map_err(decode_error)?;
        }
        let decoder = Self {
            reader,
            _runtime: runtime,
        };
        decoder.request_pcm().map_err(unsupported)?;
        Ok(decoder)
    }

    /// The source reader inserts the decoder, resampler and downmixer needed for this type.
    fn request_pcm(&self) -> windows::core::Result<()> {
        unsafe {
            let media_type = MFCreateMediaType()?;
            media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            media_type.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            media_type.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            media_type.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, TARGET_SAMPLE_RATE)?;
            media_type.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1)?;
            self.reader.SetCurrentMediaType(AUDIO, None, &media_type)
        }
    }

    /// Zero when unknown.
    pub(super) fn duration_seconds(&self) -> f64 {
        unsafe {
            self.reader
                .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
        }
        .ok()
        // Read directly: the crate's conversion to u64 would add a propsys.dll import.
        .and_then(|value| unsafe {
            let variant = &value.as_raw().Anonymous.Anonymous;
            (variant.vt == VT_UI8.0).then(|| variant.Anonymous.uhVal)
        })
        .map_or(0.0, |hundred_ns| hundred_ns as f64 / 1e7)
    }

    /// The next decoded chunk and its start time in seconds, or `None` at the end of the file.
    pub(super) fn read(&mut self) -> Result<Option<(f64, Vec<f32>)>, JobError> {
        loop {
            let mut flags = 0u32;
            let mut timestamp = 0i64;
            let mut sample = None;
            unsafe {
                self.reader.ReadSample(
                    AUDIO,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )
            }
            .map_err(decode_error)?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(JobError::new("decode", "The audio stream is damaged"));
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                self.request_pcm().map_err(unsupported)?;
            }
            if let Some(sample) = sample {
                let samples = copy_samples(&sample).map_err(decode_error)?;
                return Ok(Some((timestamp.max(0) as f64 / 1e7, samples)));
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(None);
            }
        }
    }
}

fn copy_samples(sample: &IMFSample) -> windows::core::Result<Vec<f32>> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = std::ptr::null_mut();
        let mut len = 0u32;
        buffer.Lock(&mut data, None, Some(&mut len))?;
        let samples = std::slice::from_raw_parts(data, len as usize)
            .chunks_exact(4)
            .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            .collect();
        buffer.Unlock()?;
        Ok(samples)
    }
}
