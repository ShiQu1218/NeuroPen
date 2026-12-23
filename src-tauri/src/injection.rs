//! Text injection engine.
//!
//! Injection implementation:
//! - Prefer a temporary clipboard write followed by Ctrl+V
//! - Fall back to Unicode keyboard input when the existing clipboard contains
//!   rich or protected formats that this app cannot reconstruct
//! - On failure return `InjectionError::Blocked` — do NOT retry
//!
//! Text injection flow (per spec):
//!   cache clipboard → lock window → (Mode B: Ctrl+C) →
//!   STT/LLM → verify focus → write clipboard → Ctrl+V → restore clipboard

use crate::clipboard;
use crate::window_focus;

#[derive(Debug)]
pub enum InjectionError {
    /// The target application blocked simulated Ctrl+V input.
    Blocked,
    /// The foreground window changed between trigger and injection.
    FocusChanged,
    /// Clipboard operation failed.
    ClipboardError(String),
}

impl std::fmt::Display for InjectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InjectionError::Blocked => write!(f, "此應用程式不支援自動輸入"),
            InjectionError::FocusChanged => write!(f, "輸入目標已改變，請重試"),
            InjectionError::ClipboardError(e) => write!(f, "剪貼簿錯誤: {e}"),
        }
    }
}

/// Builds one keyboard event for SendInput.
#[cfg(target_os = "windows")]
pub(crate) fn key_input(
    vk: u16,
    scan: u16,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS,
) -> windows::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, VIRTUAL_KEY,
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Press Ctrl plus one key.
#[cfg(target_os = "windows")]
fn send_ctrl_combo(
    vk: u16,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS,
) -> Result<(), InjectionError> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, KEYEVENTF_KEYUP};

    const VK_CONTROL: u16 = 0x11;
    let inputs = [
        key_input(VK_CONTROL, 0, Default::default()),
        key_input(vk, 0, flags),
        key_input(vk, 0, flags | KEYEVENTF_KEYUP),
        key_input(VK_CONTROL, 0, KEYEVENTF_KEYUP),
    ];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(InjectionError::Blocked);
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn simulate_ctrl_v() -> Result<(), InjectionError> {
    const VK_V: u16 = 0x56;
    send_ctrl_combo(VK_V, Default::default())?;
    // Small delay to let the target app process the paste
    std::thread::sleep(std::time::Duration::from_millis(100));
    Ok(())
}

/// Send the Ctrl+Insert copy shortcut. Unlike Ctrl+C, a terminal without a selection
/// ignores it instead of interrupting the running program.
#[cfg(target_os = "windows")]
pub fn send_copy_shortcut() -> Result<(), InjectionError> {
    use windows::Win32::UI::Input::KeyboardAndMouse::KEYEVENTF_EXTENDEDKEY;
    const VK_INSERT: u16 = 0x2D;
    send_ctrl_combo(VK_INSERT, KEYEVENTF_EXTENDEDKEY)
}

/// One unit of the direct-typing fallback.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypedKey {
    /// A UTF-16 code unit sent with KEYEVENTF_UNICODE.
    Unit(u16),
    /// A real Shift+Enter key press. Most apps ignore U+000A sent as a Unicode
    /// event, which flattens multi-line (list/paragraph) output into one line.
    /// Shift+Enter inserts a line break without submitting chat-style inputs.
    LineBreak,
    /// A real Tab key press, for the same reason as `LineBreak`.
    Tab,
}

/// Splits text into typed keys, mapping line breaks and tabs to real key presses.
/// CRLF and lone CR collapse into a single line break.
#[cfg(any(target_os = "windows", test))]
fn text_to_typed_keys(text: &str) -> Vec<TypedKey> {
    let mut keys = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                keys.push(TypedKey::LineBreak);
            }
            '\n' => keys.push(TypedKey::LineBreak),
            '\t' => keys.push(TypedKey::Tab),
            _ => {
                let mut buf = [0u16; 2];
                keys.extend(ch.encode_utf16(&mut buf).iter().map(|&u| TypedKey::Unit(u)));
            }
        }
    }
    keys
}

/// Type text directly so rich/protected clipboard contents never need to be
/// replaced. Characters use KEYEVENTF_UNICODE, which bypasses the active
/// keyboard layout and IME; line breaks and tabs use real key presses.
#[cfg(target_os = "windows")]
fn simulate_unicode_text(
    text: &str,
    focus_guard: &window_focus::FocusSessionGuard,
) -> Result<(), InjectionError> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };

    const KEYS_PER_CHUNK: usize = 128;
    const VK_TAB: u16 = 0x09;
    const VK_RETURN: u16 = 0x0D;
    const VK_SHIFT: u16 = 0x10;

    let keys = text_to_typed_keys(text);

    for chunk in keys.chunks(KEYS_PER_CHUNK) {
        if !focus_guard.verify_foreground() {
            return Err(InjectionError::FocusChanged);
        }

        let mut inputs = Vec::with_capacity(chunk.len() * 2);
        for key in chunk {
            match *key {
                TypedKey::Unit(unit) => {
                    inputs.push(key_input(0, unit, KEYEVENTF_UNICODE));
                    inputs.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
                TypedKey::LineBreak => {
                    inputs.push(key_input(VK_SHIFT, 0, Default::default()));
                    inputs.push(key_input(VK_RETURN, 0, Default::default()));
                    inputs.push(key_input(VK_RETURN, 0, KEYEVENTF_KEYUP));
                    inputs.push(key_input(VK_SHIFT, 0, KEYEVENTF_KEYUP));
                }
                TypedKey::Tab => {
                    inputs.push(key_input(VK_TAB, 0, Default::default()));
                    inputs.push(key_input(VK_TAB, 0, KEYEVENTF_KEYUP));
                }
            }
        }

        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent != inputs.len() as u32 {
            return Err(InjectionError::Blocked);
        }
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn simulate_ctrl_v() -> Result<(), InjectionError> {
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn simulate_unicode_text(
    _text: &str,
    _focus_guard: &window_focus::FocusSessionGuard,
) -> Result<(), InjectionError> {
    Ok(())
}

/// Normalizes every line break (LF, CRLF, lone CR) to CRLF.
fn to_clipboard_line_endings(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

/// Injects `text` into the currently locked foreground window.
///
/// Steps:
///   1. Verify focus window is unchanged → `FocusChanged` if moved
///   2. Use clipboard paste when its original formats are reconstructable
///   3. Otherwise type Unicode directly without changing the clipboard
///
/// NOTE: Clipboard restore is the caller's responsibility.
/// This avoids double-restore issues and gives the target app enough
/// time to process the paste before the clipboard content changes.
///
/// Returns the window handle that received the text.
fn inject_text_for_session(text: &str, session_id: u64) -> Result<isize, InjectionError> {
    // A clipboard cache and focus lock are both tied to this exact interaction.
    // Never let a delayed result use a newer global HWND.
    // Keep write + paste together so another flow cannot replace the temporary
    // clipboard contents between them.
    let _op = clipboard::acquire_op_lock().map_err(InjectionError::ClipboardError)?;
    let focus_guard = window_focus::acquire_session_guard(session_id)
        .map_err(|_| InjectionError::FocusChanged)?;

    // Clipboard restoration is one-shot. Recreate the snapshot when the same
    // preview session performs another Replace after its previous restore.
    clipboard::ensure_clipboard_cache_for_session_locked(session_id)
        .map_err(InjectionError::ClipboardError)?;

    // Re-check after taking the operation lock. A selection watcher can create
    // a newer focus lock while this command is waiting for clipboard access;
    // the focus guard now keeps that session stable until paste completes.
    if !focus_guard.verify_foreground() {
        return Err(InjectionError::FocusChanged);
    }

    let can_use_clipboard = clipboard::can_temporarily_replace_for_session(session_id)
        .map_err(InjectionError::ClipboardError)?;
    if can_use_clipboard {
        // CF_UNICODETEXT consumers such as Notepad expect CRLF; LF-only text can
        // be flattened into a single line, losing lists and paragraphs.
        clipboard::write_clipboard_for_session(&to_clipboard_line_endings(text), session_id)
            .map_err(InjectionError::ClipboardError)?;

        // Writing the clipboard can yield briefly to Windows. Verify once more
        // so we never paste into a target that changed in that interval.
        if !focus_guard.verify_foreground() {
            return Err(InjectionError::FocusChanged);
        }
        simulate_ctrl_v()?;
    } else {
        simulate_unicode_text(text, &focus_guard)?;
    }

    println!(
        "[injection] Injected {} chars for HWND {} session {session_id} via {}",
        text.len(),
        focus_guard.hwnd(),
        if can_use_clipboard {
            "clipboard"
        } else {
            "unicode"
        }
    );
    Ok(focus_guard.hwnd())
}

pub fn inject_text_with_undo_for_session(
    text: &str,
    record_for_undo: bool,
    session_id: u64,
) -> Result<(), InjectionError> {
    let hwnd = inject_text_for_session(text, session_id)?;
    if record_for_undo {
        crate::undo::record_injection(hwnd, text);
    } else {
        // A Replace action may have overwritten selected text, so the old
        // direct-injection record is no longer safe to backspace.
        crate::undo::clear_last_injection();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_breaks_become_key_presses_not_unicode_units() {
        let keys = text_to_typed_keys("a\n- b\r\n\tc\rd");
        assert_eq!(
            keys,
            vec![
                TypedKey::Unit('a' as u16),
                TypedKey::LineBreak,
                TypedKey::Unit('-' as u16),
                TypedKey::Unit(' ' as u16),
                TypedKey::Unit('b' as u16),
                TypedKey::LineBreak,
                TypedKey::Tab,
                TypedKey::Unit('c' as u16),
                TypedKey::LineBreak,
                TypedKey::Unit('d' as u16),
            ]
        );
    }

    #[test]
    fn clipboard_text_uses_crlf() {
        assert_eq!(
            to_clipboard_line_endings("a\nb\r\nc\rd"),
            "a\r\nb\r\nc\r\nd"
        );
    }

    #[test]
    fn astral_characters_stay_as_surrogate_pairs() {
        assert_eq!(text_to_typed_keys("😀").len(), 2);
    }
}
