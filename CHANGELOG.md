# Changelog

This project uses a simple changelog format inspired by Keep a Changelog.

## [Unreleased]

### Added

- Public contributor guidance in `CONTRIBUTING.md`
- Repository conduct expectations in `CODE_OF_CONDUCT.md`
- GitHub issue and pull request templates
- Public roadmap in `ROADMAP.md`

### Changed

- README and `README.zh-TW.md` now surface contribution flow, roadmap, changelog, and maintainer expectations

## [0.4.1] - 2026-12-26

### Fixed

- The Quick Action icon now appears more reliably when selecting text in Obsidian and on web pages. NeuroPen checks the original selection location and retries when the editor reports the text before its position is available
- Switching windows or starting another input cancels a pending selection check so the icon and copy shortcut do not target the wrong window

## [0.4.0] - 2026-12-23

### Added

- Vocabulary terms now guide the speech engine itself (GPT Transcribe, local Whisper, and Qwen3-ASR), not only LLM refinement. With the cloud engine selected, the terms are sent to OpenAI together with the audio
- A failed transcription can be retried from the recording indicator without speaking again. The audio stays in memory only, for at most 10 minutes, and audio recorded for a local engine is never uploaded by a retry
- The recording indicator shows the live microphone level and warns after 3 seconds without sound
- A setup guide opens on first launch when no speech engine is ready, with a field to try the first dictation
- Replacement rules ("when I say X, write Y") fix a recurring misrecognition or expand a spoken shortcut into multi-line text. They work on the device, without an LLM and in incognito mode
- "Always write as" in Quick Action corrects a selected word in any app and remembers the correction for later dictation
- Audio and video files can be transcribed in Settings → Voice Workflow, with progress, cancel, copy, and TXT or SRT export. With the cloud engine selected, the audio is uploaded to OpenAI in segments
- Optional: assistant requests can include the visible text of the active window, so "reply to this email" works without selecting anything. Off by default and never used in incognito mode; such answers always open in the preview

### Changed

- Default LLM models are now `gpt-6-luna` for OpenAI and `deepseek-flash` for DeepSeek, both with thinking disabled. Saved `gpt-4o-mini`, `gpt-4.1-mini`, and `deepseek-chat` selections are upgraded automatically
- Default LLM models are also updated to `claude-haiku-5-5` for Claude, `gemini-3.5-flash-lite` for Gemini, `~openai/gpt-luna-latest` for OpenRouter, `qwen3.7-plus` for Qwen, `doubao-seed-2-0-lite-260428` for Doubao, and `qwen3.5:4b` for Ollama, with thinking off or minimal so dictated text is pasted sooner. Saved `doubao-seed-1-6-250615` (retired) and `qwen-plus` (retiring on 2027-03-01) selections are upgraded automatically; other saved selections are kept
- The speech engine is prepared while the user is still speaking, so the first transcript no longer waits for a model load or a new connection
- SenseVoice, Moonshine, and Qwen3-ASR transcribe long dictation while the user is still speaking, so only the last segment remains after the hotkey is released. If a recording is cancelled, the text produced so far is discarded
- Links in the preview are shown as text with their full URL and can no longer be clicked, so a manipulated answer cannot send window text to a website
- Removed the retiring GPT-4o Mini Transcribe option; saved selections move to GPT Transcribe

## [0.3.6] - 2026-11-01

### Added

- Qwen3-ASR 0.6B (int8) as a local speech-to-text model with 52 languages and dialects and the strongest Chinese accuracy of the local models; about 940 MB to download and about 2 GB of RAM while loaded. Recordings longer than 18 seconds are split at the quietest point and joined, so long dictation is no longer cut off
- Kokoro v1.1 multilingual local text-to-speech for Chinese, English, and mixed text, with 103 built-in voices. It runs inside the app, plays each sentence as soon as it is generated, and no longer needs the Piper command-line tool for Chinese and English. Install it from Settings → TTS (about 140 MB)

### Changed

- SenseVoice and Moonshine now run on the sherpa-onnx runtime instead of hand-written ONNX Runtime code, using the same model files. The installer now places the sherpa-onnx and ONNX Runtime DLLs next to the executable
- Default LLM models are updated to `claude-sonnet-5-5` for Claude, `gemini-3.8-flash` for Gemini, and `grok-4.3` for Grok. Saved selections of the retired `claude-3-5-sonnet-latest`, `gemini-1.5-flash`, and `grok-2-latest` are upgraded automatically
- Claude text requests allow up to 4096 output tokens instead of 1024, so long translations and rewrites are no longer cut off
- With Kokoro active, only Chinese and English are read with it; German, French, Spanish, Russian, and Arabic still use an installed Piper voice
- Local GPU builds use a short target directory to avoid Windows path-length failures

### Fixed

- Multi-line output typed directly into apps that block clipboard replacement now keeps its line breaks and tabs instead of flattening into one line, and clipboard injection writes CRLF line endings so lists and paragraphs survive in Notepad-style editors
- Dark theme surfaces that use the light zinc background now follow the dark palette

## [0.3.5] - 2026-10-14

### Added

- Hands-free recording mode: press the recording hotkey once to start and again to finish, selectable under Settings → General → Shortcuts alongside the existing hold-to-speak mode
- Finish and Cancel buttons on the recording indicator; Cancel discards the captured audio without transcription or upload and restores the clipboard

### Changed

- LLM refinement of dictated text now removes filler words and stutters, follows spoken self-corrections, formats explicit lists and email structure, and treats the transcript as content rather than instructions
- The ready status text no longer assumes hold-to-speak, and the new recording strings are translated for all locales

### Removed

- Upload document button from the preview quick-action presets

## [0.3.4] - 2026-10-11

### Added

- OpenAI GPT Transcribe as the default cloud speech-to-text model, with GPT-4o Mini Transcribe as a lower-cost option
- zh-TW introduction video build scripts under `scripts/intro-video/`

### Changed

- Cloud transcription now sends one final request after the recording hotkey is released; existing `whisper-1` settings upgrade to GPT Transcribe automatically
- All locales are synchronized with the Traditional Chinese source strings, and the preference clearing label now states that it deletes data
- Development builds emit less debug output and keep build artifacts inside the project directory

### Fixed

- Quick Actions stay available in fullscreen editors and maximized browsers
- Reduced passive mouse tracking overhead while games are in the foreground
- LLM streaming now handles mid-stream errors and completion markers
- Preview replacement targets are preserved across repeated actions and dialog replacements
- Status messages no longer take focus from the screenshot overlay and cancel the selection
- Hardened clipboard, hotkey, injection, focus locking, history, preference learning, TTS, and undo workflows
- Stabilized state synchronization across the main, preview, and history windows

## [0.3.3] - 2026-07-20

### Added

- Tray menu controls for switching the active LLM provider and model without opening Settings
- OpenRouter as a supported LLM provider
- On-demand local model refresh from the tray for Ollama, llama.cpp, and LM Studio

### Changed

- LLM provider-specific model choices now stay synchronized across the tray, Settings, and active windows
- Selection Quick Action detection now requires a deliberate text-selection gesture and validates visible selection geometry before showing the launcher
- Assistant chat and preview output preserve the model response structure more faithfully

### Fixed

- Stabilized LM Studio requests that use retained document attachments
- Hardened attachment imports and refreshed audited dependencies
- Updated the Windows Whisper build dependency path for improved bindgen compatibility

## [0.2.6] - 2026-03-14

### Notes

- `0.2.6` is the current published application version at the time this changelog was introduced.
- Historical release details before this file existed have not been backfilled yet.
