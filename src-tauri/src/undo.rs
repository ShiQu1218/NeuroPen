//! Undo stack for text injection.
//!
//! Phase 1 implementation:
//! - Stores the last direct injection so `Alt+Z` can revert it
//! - Only Mode A (direct STT injection) is undoable
//! - LLM Preview Window "Replace" actions are NOT tracked here
//!
//! Undo strategy:
//!   The injected text sits right after the cursor position.
//!   We simulate Backspace N times to remove the injected characters.

use crate::selection::{is_any_modifier_held, is_key_held, user_input_generation};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const VK_Z: i32 = 0x5A;
const KEY_RELEASE_TIMEOUT: Duration = Duration::from_secs(2);

/// A record of a single direct injection that can be undone.
#[derive(Debug, Clone)]
struct InjectionRecord {
    /// The window handle that received the injection.
    hwnd: isize,
    /// Backspaces needed to remove the injected text.
    backspaces: usize,
    /// User input counter at injection time. Once it moves, the text before the
    /// cursor may no longer be the injected text.
    input_generation: u64,
}

static LAST_INJECTION: Mutex<Option<InjectionRecord>> = Mutex::new(None);
static UNDO_RUNNING: Mutex<()> = Mutex::new(());

/// Records a completed injection for potential undo.
pub fn record_injection(hwnd: isize, injected: &str) {
    let backspaces = count_backspaces(injected);
    println!("[undo] Recorded injection of {backspaces} chars for HWND {hwnd}");
    set_last_injection(Some(InjectionRecord {
        hwnd,
        backspaces,
        input_generation: user_input_generation(),
    }));
}

/// Drops any pending direct-injection undo record.
///
/// Replace flows can overwrite a selection, so backspacing the previous record
/// afterwards would delete unrelated user content.
pub fn clear_last_injection() {
    set_last_injection(None);
}

fn set_last_injection(record: Option<InjectionRecord>) {
    if let Ok(mut guard) = LAST_INJECTION.lock() {
        *guard = record;
    }
}

/// Counts user-visible characters, because editors delete a whole emoji sequence or
/// accented letter with one Backspace.
///
/// shortcut: covers emoji and Latin combining marks only and counts too few when unsure,
/// use the unicode-segmentation crate if undo must be exact for every script.
fn count_backspaces(text: &str) -> usize {
    let mut count = 0;
    let mut open_flag = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let is_flag_half = matches!(ch, '\u{1F1E6}'..='\u{1F1FF}');
        if is_flag_half && open_flag {
            open_flag = false;
            continue;
        }
        open_flag = is_flag_half;
        match ch {
            '\r' if chars.peek() == Some(&'\n') => {}
            // Zero-width joiner: the next character belongs to the same emoji.
            '\u{200D}' => {
                chars.next();
            }
            '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{1F3FB}'..='\u{1F3FF}'
            | '\u{E0020}'..='\u{E01EF}' => {}
            _ => count += 1,
        }
    }
    count
}

/// Reverts the last recorded injection by simulating Backspace keys.
/// Returns `Ok(true)` if an undo was performed, `Ok(false)` if nothing to undo, and
/// `None` when another undo is still running.
pub fn undo_last_injection() -> Option<Result<bool, String>> {
    let _running = UNDO_RUNNING.try_lock().ok()?;
    let record = LAST_INJECTION
        .lock()
        .ok()
        .and_then(|mut guard| guard.take());
    let Some(record) = record else {
        println!("[undo] Nothing to undo");
        return Some(Ok(false));
    };

    // Alt+Backspace is itself an undo shortcut in many editors, so the hotkey must be
    // released before the first Backspace.
    if !wait_for_hotkey_release() {
        set_last_injection(Some(record));
        return Some(Err("請先放開快速鍵，再試一次復原。".into()));
    }

    println!(
        "[undo] Undoing {} chars for HWND {}",
        record.backspaces, record.hwnd
    );
    Some(send_backspaces(record).map(|()| true))
}

fn wait_for_hotkey_release() -> bool {
    let deadline = Instant::now() + KEY_RELEASE_TIMEOUT;
    while is_any_modifier_held() || is_key_held(VK_Z) {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

/// Sends the remaining Backspaces one by one. The target is checked before every key, and
/// an interrupted undo keeps only the part that was not removed yet.
fn send_backspaces(mut record: InjectionRecord) -> Result<(), String> {
    while record.backspaces > 0 {
        if user_input_generation() != record.input_generation {
            return Err("貼上後已有其他輸入，已取消復原以免刪除其他文字。".into());
        }
        // Verify the record's original target rather than the latest global
        // lock. A newer session may have captured another HWND meanwhile.
        if !crate::window_focus::is_foreground_hwnd(record.hwnd) {
            set_last_injection(Some(record));
            return Err("焦點視窗已變更，已停止復原。請切回原視窗後再試。".into());
        }
        if is_any_modifier_held() {
            set_last_injection(Some(record));
            return Err("復原時有按鍵被按住，已停止復原。請放開後再試。".into());
        }
        // A key-down may reach the target even when the call reports a failure,
        // so count it as removed first to never delete one character too many.
        record.backspaces -= 1;
        if !press_backspace() {
            set_last_injection(Some(record));
            return Err("此應用程式不支援自動復原。".into());
        }
        // Small delay between keystrokes to avoid overwhelming the target app
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn press_backspace() -> bool {
    use crate::injection::key_input;
    use windows::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, KEYEVENTF_KEYUP};

    const VK_BACK: u16 = 0x08;
    let inputs = [
        key_input(VK_BACK, 0, Default::default()),
        key_input(VK_BACK, 0, KEYEVENTF_KEYUP),
    ];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent == inputs.len() as u32
}

#[cfg(not(target_os = "windows"))]
fn press_backspace() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backspaces_match_visible_characters() {
        for (text, expected) in [
            ("", 0),
            ("你好 a", 4),
            ("a\r\nb\nc", 5),
            ("e\u{0301}", 1),
            ("👍🏽", 1),
            ("👨‍👩‍👧", 1),
            ("❤️", 1),
            ("🇹🇼🇯🇵", 2),
        ] {
            assert_eq!(count_backspaces(text), expected, "{text:?}");
        }
    }
}
