# Roadmap

Last updated: 2026-12-23

This roadmap is directional, not a guarantee. It lists the areas that change how the app feels to use, in priority order.

## Product Directions

### 1. Understand the user's words

Names, jargon, and mixed-language terms should be right the first time. Vocabulary now reaches the speech engine itself. Next: suggest new vocabulary terms from corrections the user makes after a paste.

### 2. Feel instant

The wait after the user stops speaking should be short enough not to notice. The speech engine now warms up while the user talks. Next: measure key-release-to-text time on real recordings, then evaluate live transcription for long dictation.

### 3. Never lose speech

Spoken text must survive network failures, closed windows, and mistakes. Failed transcriptions can now be retried, and undeliverable text opens in the preview window. Next: recover a recording after the app itself closes, as an opt-in because it stores audio on disk.

### 4. Always show what is happening

The user should know at a glance that the microphone hears them. The indicator now shows the input level and warns about silence. Next: report a microphone that disconnects during a recording.

### 5. First success in one minute

A new user should complete one dictation without reading documentation. A setup guide now opens on first launch. Next: recommend a local model based on the computer's memory and language.

## Engineering Priorities

- Replace models before their provider shuts them down; check provider deprecation pages before each release
- Add regression tests around routing, settings persistence, and backend commands
- Document manual verification steps for Windows-specific workflows

## Non-Goals

- Immediate cross-platform parity with macOS or Linux
- Replacing the current Tauri desktop architecture in the short term
