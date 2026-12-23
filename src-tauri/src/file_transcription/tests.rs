use super::*;

fn cue(start_ms: u64, end_ms: u64, text: &str) -> Cue {
    Cue {
        start_ms,
        end_ms,
        text: text.into(),
    }
}

#[test]
fn srt_numbers_cues_and_formats_times() {
    assert_eq!(srt_time(3_723_045), "01:02:03,045");
    assert_eq!(
        to_srt(&[cue(0, 2_500, "Hello."), cue(4_000, 61_001, "two\n\nlines")]),
        "1\r\n00:00:00,000 --> 00:00:02,500\r\nHello.\r\n\r\n\
         2\r\n00:00:04,000 --> 00:01:01,001\r\ntwo lines\r\n\r\n"
    );
}

/// Tone with a pause every 6 s, fed in uneven chunks.
#[test]
fn segments_cut_at_pauses_and_cover_the_timeline_once() {
    let mut audio = vec![0.5f32; 30 * RATE];
    for pause in (6..30).step_by(6) {
        audio[pause * RATE..pause * RATE + 2 * FRAME_SAMPLES].fill(0.0);
    }
    let mut segmenter = Segmenter::default();
    let mut segments = Vec::new();
    let mut fed = 0;
    for chunk in audio.chunks(7_001) {
        segmenter.push(fed as f64 / RATE as f64, chunk.to_vec());
        fed += chunk.len();
        while let Some(segment) = segmenter.next(false) {
            segments.push(segment);
        }
    }
    while let Some(segment) = segmenter.next(true) {
        segments.push(segment);
    }

    let mut expected_start = 0;
    for (start, segment) in &segments {
        assert_eq!(*start, expected_start);
        assert!(segment.len() <= SEGMENT_SECONDS.1 * RATE);
        expected_start += segment.len();
    }
    assert_eq!(expected_start, audio.len());
    assert_eq!(segments[0].1.len(), 6 * RATE + FRAME_SAMPLES / 2);
}

#[test]
fn a_timestamp_gap_becomes_silence_and_cue_times_skip_it() {
    let mut segmenter = Segmenter::default();
    segmenter.push(2.0, vec![0.5; RATE]);
    let (start, segment) = segmenter.next(true).unwrap();
    assert_eq!((start, segment.len()), (0, 3 * RATE));
    assert_eq!(audible_range(&segment), Some((2 * RATE, 3 * RATE)));
    assert_eq!(audible_range(&[0.0; 4_000]), None);
}

#[test]
fn a_gap_too_long_to_buffer_is_jumped_over_once() {
    let mut segmenter = Segmenter::default();
    assert_eq!(segmenter.push(0.0, vec![0.5; RATE]), None);
    let (start, before) = segmenter.push(10_000.0, vec![0.5; RATE]).unwrap();
    assert_eq!((start, before.len()), (0, RATE));
    assert_eq!(segmenter.push(10_001.0, vec![0.5; RATE]), None);
    let (start, after) = segmenter.next(true).unwrap();
    assert_eq!((start, after.len()), (10_000 * RATE, 2 * RATE));
}

#[test]
fn only_transient_cloud_errors_are_retried() {
    use reqwest::StatusCode;
    let status = |code| stt::openai_error_message(code, "");
    for (error, attempts) in [
        (status(StatusCode::TOO_MANY_REQUESTS), 4),
        (status(StatusCode::BAD_GATEWAY), 4),
        ("OpenAI transcription request failed: reset".to_string(), 4),
        (status(StatusCode::UNAUTHORIZED), 1),
        (status(StatusCode::BAD_REQUEST), 1),
    ] {
        let mut calls = 0;
        let result = with_retries(&AtomicBool::new(false), Duration::ZERO, || {
            calls += 1;
            Err(error.clone())
        });
        assert_eq!((result, calls), (Err(error.clone()), attempts));
    }
    let cancelled = with_retries(&AtomicBool::new(true), Duration::from_secs(60), || {
        Err(status(StatusCode::BAD_GATEWAY))
    });
    assert_eq!(cancelled, Ok(None));
}

fn write_wav(path: &Path, rate: u32, channels: u16, seconds: u32) {
    let data_len = rate * seconds * u32::from(channels) * 2;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    wav.extend_from_slice(&(channels * 2).to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for frame in 0..rate * seconds {
        let value = (f64::from(frame) * 440.0 * std::f64::consts::TAU / f64::from(rate)).sin();
        for _ in 0..channels {
            wav.extend_from_slice(&((value * 16_000.0) as i16).to_le_bytes());
        }
    }
    std::fs::write(path, wav).unwrap();
}

#[test]
fn media_foundation_decodes_a_wav_to_16k_mono() {
    let path = std::env::temp_dir().join(format!("neuropen-decode-{}-聲.wav", std::process::id()));
    write_wav(&path, 44_100, 2, 3);

    let mut decoder = decoder::AudioDecoder::open(&path).unwrap();
    assert!((decoder.duration_seconds() - 3.0).abs() < 0.1);
    let mut samples = Vec::new();
    while let Some((_, chunk)) = decoder.read().unwrap() {
        samples.extend(chunk);
    }
    drop(decoder);
    std::fs::remove_file(&path).unwrap();

    assert!(samples.len().abs_diff(3 * RATE) < RATE / 10, "{}", samples.len());
    let peak = samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    assert!((0.4..0.6).contains(&peak), "{peak}");
}

#[test]
fn a_file_that_is_not_media_is_reported_as_unsupported() {
    let path = std::env::temp_dir().join(format!("neuropen-junk-{}.mp3", std::process::id()));
    std::fs::write(&path, b"not audio").unwrap();
    let error = decoder::AudioDecoder::open(&path).map(drop).unwrap_err();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(error.code, "unsupported");
}

/// Run with: NEUROPEN_SHERPA_MODEL_DIR=<Qwen3-ASR dir> NEUROPEN_FILE_STT_INPUTS=<file;file>
/// cargo test transcribes_real_files -- --ignored --nocapture
#[test]
#[ignore = "requires a downloaded model"]
fn transcribes_real_files() {
    let config = SttConfig {
        engine: SttEngine::Qwen3Asr,
        model_path: std::env::var("NEUROPEN_SHERPA_MODEL_DIR").expect("NEUROPEN_SHERPA_MODEL_DIR"),
        language: "auto".into(),
        vocabulary: Vec::new(),
    };
    let inputs = std::env::var("NEUROPEN_FILE_STT_INPUTS").expect("NEUROPEN_FILE_STT_INPUTS");
    for input in inputs.split(';') {
        let started = std::time::Instant::now();
        let mut cues = Vec::new();
        let mut total = 0.0;
        let status = run(
            Path::new(input),
            &config,
            &AtomicBool::new(false),
            || true,
            |_, duration, cue| {
                total = duration;
                cues.extend(cue);
            },
        )
        .unwrap();
        println!(
            "== {input}: {total:.1}s audio in {:.1}s\n{}",
            started.elapsed().as_secs_f32(),
            to_srt(&cues)
        );
        assert_eq!(status, Status::Done);
        assert!(cues.windows(2).all(|w| w[0].end_ms <= w[1].start_ms));
        assert!(cues.iter().all(|c| c.start_ms < c.end_ms));
    }
}
