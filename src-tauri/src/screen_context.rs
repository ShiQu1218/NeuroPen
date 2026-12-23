//! Visible text of one window, read with UI Automation for a single assistant request.
//! The text is returned to the caller and never logged or stored.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const WAIT_LIMIT: Duration = Duration::from_millis(800);
/// Shorter than `WAIT_LIMIT`, so a large window still returns what was collected.
const WALK_LIMIT: Duration = Duration::from_millis(600);
const MAX_ELEMENTS: usize = 1500;
const MAX_CHARS: usize = 6000;
/// Collect more than is kept, so truncation can still centre on the focused element.
const MAX_COLLECTED_CHARS: usize = MAX_CHARS * 4;
/// Shorter repeats of an ancestor's text are kept: "1" or "OK" may be real content.
const MIN_CONTAINED_CHARS: usize = 8;
/// Chromium builds a page's accessibility tree some time after it is first asked.
const RETRY_DELAY: Duration = Duration::from_millis(50);

/// One reader at a time: a hung target app must not collect stuck threads.
static BUSY: AtomicBool = AtomicBool::new(false);

struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

/// Embedded objects show up as U+FFFC in TextPattern output.
fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c == '\u{fffc}' || c.is_whitespace())
}

/// Text in reading order. `ancestors` drops parent/child repeats.
#[derive(Default)]
struct Collector {
    fragments: Vec<String>,
    ancestors: Vec<(usize, String)>,
    chars: usize,
    focus: Option<usize>,
    /// Set by document, edit and text content; titles and control names are not enough.
    has_content: bool,
}

impl Collector {
    /// Text that makes the window worth sending, even when an ancestor already named it.
    fn push_content(&mut self, depth: usize, text: &str) {
        self.has_content |= !is_blank(text);
        self.push(depth, text);
    }

    fn push(&mut self, depth: usize, text: &str) {
        let text = text.trim();
        if is_blank(text) {
            return;
        }
        while self.ancestors.last().is_some_and(|(d, _)| *d >= depth) {
            self.ancestors.pop();
        }
        let length = text.chars().count();
        let repeated = self.ancestors.iter().any(|(_, seen)| {
            seen == text || (length >= MIN_CONTAINED_CHARS && seen.contains(text))
        });
        if repeated {
            return;
        }
        self.chars += length;
        self.ancestors.push((depth, text.to_string()));
        self.fragments.push(text.to_string());
    }

    fn mark_focus(&mut self) {
        self.focus = Some(self.fragments.len());
    }

    fn is_full(&self) -> bool {
        self.chars >= MAX_COLLECTED_CHARS
    }

    /// Keeps the part around the focused element, or the beginning without one.
    fn finish(self, max_chars: usize) -> String {
        if !self.has_content {
            return String::new();
        }
        let joined = self.fragments.join("\n");
        let total = joined.chars().count();
        let before: usize = self
            .fragments
            .iter()
            .take(self.focus.unwrap_or(0))
            .map(|fragment| fragment.chars().count() + 1)
            .sum();
        let start = before
            .saturating_sub(max_chars / 2)
            .min(total.saturating_sub(max_chars));
        joined.chars().skip(start).take(max_chars).collect()
    }
}

/// What one pass over a window found. With a document (web page, editor) only the title,
/// the document and a focused field are used: the rest is application UI, which in a
/// browser includes other tabs.
#[derive(Default)]
struct Reading {
    documents: Collector,
    other: Collector,
    has_document: bool,
    /// Browsers and Electron apps: without a document everything found is UI.
    browser: bool,
}

impl Reading {
    fn title(&mut self, title: &str) {
        self.documents.push(0, title);
        self.other.push(0, title);
    }

    fn finish(self, max_chars: usize) -> String {
        if self.has_document {
            self.documents.finish(max_chars)
        } else if self.browser {
            String::new()
        } else {
            self.other.finish(max_chars)
        }
    }
}

/// Visible text of the window bound to `request_id`; empty when there is nothing to use.
#[tauri::command]
pub async fn get_screen_context(request_id: String) -> String {
    let Some(hwnd) = crate::window_focus::request_hwnd(&request_id) else {
        return String::new();
    };
    tauri::async_runtime::spawn_blocking(move || read_window_text(hwnd))
        .await
        .unwrap_or_default()
}

/// Called when a recording starts, so that Chromium has its page tree ready by the time
/// the request is read. Connects only; no text is read.
#[tauri::command]
pub async fn prime_screen_context(session_id: u64) {
    let Some(hwnd) = crate::window_focus::session_hwnd(session_id) else {
        return;
    };
    let _ = tauri::async_runtime::spawn_blocking(move || prime(hwnd)).await;
}

fn prime(hwnd: isize) {
    gather(WAIT_LIMIT, move |_| connect(hwnd));
}

fn read_window_text(hwnd: isize) -> String {
    gather(WAIT_LIMIT, move |collector| collect(hwnd, collector))
}

fn lock(reading: &Mutex<Reading>) -> MutexGuard<'_, Reading> {
    reading.lock().unwrap_or_else(|error| error.into_inner())
}

/// Runs `work` on its own thread and returns whatever it collected within `wait`. Text is
/// only added after its password checks, so a partial result is as safe as a full one.
fn gather(wait: Duration, work: impl FnOnce(&Mutex<Reading>) + Send + 'static) -> String {
    let deadline = Instant::now() + wait;
    // After a short recording the priming call may still be running.
    while BUSY.swap(true, Ordering::SeqCst) {
        if Instant::now() >= deadline {
            return String::new();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let busy = Busy;
    let reading = Arc::new(Mutex::new(Reading::default()));
    let shared = Arc::clone(&reading);
    let (sender, receiver) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("screen-context".into())
        .spawn(move || {
            let _busy = busy;
            work(&shared);
            // Released before the caller wakes, so the next call is not turned away.
            drop(_busy);
            let _ = sender.send(());
        });
    if spawned.is_err() {
        return String::new();
    }
    let _ = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    let collected = std::mem::take(&mut *lock(&reading));
    collected.finish(MAX_CHARS)
}

#[cfg(not(target_os = "windows"))]
fn collect(_hwnd: isize, _reading: &Mutex<Reading>) {}

#[cfg(not(target_os = "windows"))]
fn connect(_hwnd: isize) {}

/// UI Automation for one window, unless it is ours or gone.
#[cfg(target_os = "windows")]
unsafe fn with_automation(
    hwnd: isize,
    work: impl FnOnce(
        &windows::Win32::UI::Accessibility::IUIAutomation,
        windows::Win32::Foundation::HWND,
    ) -> windows::core::Result<()>,
) {
    use windows::core::Interface;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation, IUIAutomation2};
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

    let window = HWND(hwnd as *mut _);
    let mut owner = 0u32;
    GetWindowThreadProcessId(window, Some(&mut owner));
    if owner == 0 || owner == GetCurrentProcessId() {
        return;
    }

    let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
    // The COM objects are dropped with this block, before COM is released.
    if let Ok(automation) =
        CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
    {
        // Lets a call into a hung app fail eventually, which frees `BUSY`.
        if let Ok(timeouts) = automation.cast::<IUIAutomation2>() {
            let limit = WAIT_LIMIT.as_millis() as u32;
            let _ = timeouts.SetConnectionTimeout(limit);
            let _ = timeouts.SetTransactionTimeout(limit);
        }
        let _ = work(&automation, window);
    }
    if initialized {
        CoUninitialize();
    }
}

#[cfg(target_os = "windows")]
fn class_name(window: windows::Win32::Foundation::HWND) -> String {
    let mut buffer = [0u16; 128];
    let length =
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

/// Asks Chromium's render widgets for their page, which switches web accessibility on.
/// Windows of other apps have no such child and are left alone.
#[cfg(target_os = "windows")]
fn connect(hwnd: isize) {
    use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows::Win32::UI::Accessibility::*;
    use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;

    unsafe extern "system" fn find_widgets(child: HWND, found: LPARAM) -> BOOL {
        if class_name(child) == "Chrome_RenderWidgetHostHWND" {
            (*(found.0 as *mut Vec<HWND>)).push(child);
        }
        BOOL(1)
    }

    unsafe {
        with_automation(hwnd, |automation, window| {
            let mut widgets: Vec<HWND> = Vec::new();
            let _ = EnumChildWindows(
                window,
                Some(find_widgets),
                LPARAM(&mut widgets as *mut _ as isize),
            );
            let document = automation.CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &windows::core::VARIANT::from(UIA_DocumentControlTypeId.0),
            )?;
            for widget in widgets {
                let page = automation
                    .ElementFromHandle(widget)
                    .and_then(|element| element.FindFirst(TreeScope_Subtree, &document));
                // Chromium prepares line layout only once a text range is asked for, and
                // until then a field's visible text comes back empty. No text is fetched.
                let _ = page
                    .and_then(|page| {
                        page.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                    })
                    .and_then(|pattern| pattern.GetVisibleRanges());
            }
            Ok(())
        });
    }
}

#[cfg(target_os = "windows")]
fn collect(hwnd: isize, reading: &Mutex<Reading>) {
    let deadline = Instant::now() + WALK_LIMIT;
    unsafe {
        with_automation(hwnd, |automation, window| {
            let class = class_name(window);
            let browser = class.starts_with("Chrome_WidgetWin") || class == "MozillaWindowClass";
            // Covers a recording that started before Chromium could be primed.
            connect(hwnd);
            loop {
                *lock(reading) = Reading {
                    browser,
                    ..Reading::default()
                };
                walk_window(automation, window, reading, deadline)?;
                // A page that is still loading its tree has no document content yet.
                if !browser
                    || lock(reading).documents.has_content
                    || Instant::now() + RETRY_DELAY >= deadline
                {
                    return Ok(());
                }
                std::thread::sleep(RETRY_DELAY);
            }
        });
    }
}

#[cfg(target_os = "windows")]
unsafe fn walk_window(
    automation: &windows::Win32::UI::Accessibility::IUIAutomation,
    window: windows::Win32::Foundation::HWND,
    reading: &Mutex<Reading>,
    deadline: Instant,
) -> windows::core::Result<()> {
    use windows::Win32::UI::Accessibility::*;

    let cache = automation.CreateCacheRequest()?;
    for property in [
        UIA_NamePropertyId,
        UIA_ControlTypePropertyId,
        UIA_IsOffscreenPropertyId,
        UIA_IsPasswordPropertyId,
        UIA_HasKeyboardFocusPropertyId,
        UIA_FrameworkIdPropertyId,
    ] {
        cache.AddProperty(property)?;
    }
    let walker = automation.ControlViewWalker()?;
    let password = automation.CreatePropertyCondition(
        UIA_IsPasswordPropertyId,
        &windows::core::VARIANT::from(true),
    )?;

    // (element, depth, inside a control whose text is only a label, inside a document)
    let mut stack = vec![(
        automation.ElementFromHandleBuildCache(window, &cache)?,
        0usize,
        false,
        false,
    )];
    let mut visited = 0;

    while let Some((element, depth, in_control, in_document)) = stack.pop() {
        if visited >= MAX_ELEMENTS
            || lock(reading).documents.is_full()
            || Instant::now() >= deadline
        {
            break;
        }
        visited += 1;
        // The sibling is queued first so it is read after this element's subtree.
        if depth > 0 {
            if let Ok(next) = walker.GetNextSiblingElementBuildCache(&element, &cache) {
                stack.push((next, depth, in_control, in_document));
            }
        }
        // Unknown counts as hidden or secret.
        if element.CachedIsPassword().map_or(true, |v| v.as_bool())
            || element.CachedIsOffscreen().map_or(true, |v| v.as_bool())
        {
            continue;
        }
        let control = element.CachedControlType()?;
        // Application chrome, skipped with everything inside: tab headers name other tabs.
        if [
            UIA_ScrollBarControlTypeId,
            UIA_MenuBarControlTypeId,
            UIA_TitleBarControlTypeId,
            UIA_ToolBarControlTypeId,
            UIA_TabItemControlTypeId,
            UIA_StatusBarControlTypeId,
            UIA_ToolTipControlTypeId,
        ]
        .contains(&control)
        {
            continue;
        }
        let in_control = in_control
            || [
                UIA_ButtonControlTypeId,
                UIA_SplitButtonControlTypeId,
                UIA_CheckBoxControlTypeId,
                UIA_RadioButtonControlTypeId,
                UIA_MenuControlTypeId,
                UIA_MenuItemControlTypeId,
            ]
            .contains(&control);
        let is_document = control == UIA_DocumentControlTypeId;
        let in_document = in_document || is_document;
        let focused = element.CachedHasKeyboardFocus().is_ok_and(|v| v.as_bool());
        // A field being typed in belongs to the request even outside the document.
        let focused_field = focused && control == UIA_EditControlTypeId && !in_document;
        let add = |depth: usize, text: &str, content: bool| {
            let mut reading = lock(reading);
            let add_to = |collector: &mut Collector| {
                if content {
                    collector.push_content(depth, text);
                } else {
                    collector.push(depth, text);
                }
            };
            if in_document || focused_field {
                add_to(&mut reading.documents);
            }
            if !in_document && !reading.other.is_full() {
                add_to(&mut reading.other);
            }
        };
        {
            let mut reading = lock(reading);
            reading.has_document |= is_document;
            if focused {
                reading.documents.mark_focus();
                reading.other.mark_focus();
            }
        }
        if let Ok(name) = element.CachedName() {
            let name = name.to_string();
            if depth == 0 {
                lock(reading).title(&name);
            } else {
                add(
                    depth,
                    &name,
                    control == UIA_TextControlTypeId && !in_control,
                );
            }
        }

        // A web document, also one embedded through WebView2, is walked element by element:
        // its text range would also carry the tab strips and toolbars drawn inside it.
        let is_text_surface = is_document
            && !lock(reading).browser
            && element.CachedFrameworkId().map_or(true, |id| id != "Chrome");
        if is_text_surface
            || control == UIA_EditControlTypeId
            || control == UIA_ComboBoxControlTypeId
        {
            // A container's text range would include its password descendants, so such a
            // container is walked element by element instead. "Not found" is an error with
            // a success code; any other failure counts as "may contain one".
            let secret_free = match element.FindFirst(TreeScope_Descendants, &password) {
                Ok(_) => false,
                Err(error) => error.code().is_ok(),
            };
            // Only the visible ranges: a field's value would include scrolled-out text.
            if let Some(text) = secret_free.then(|| visible_text(&element)).flatten() {
                add(depth + 1, &text, !in_control);
                continue;
            }
        }

        if let Ok(child) = walker.GetFirstChildElementBuildCache(&element, &cache) {
            stack.push((child, depth + 1, in_control, in_document));
        }
    }

    Ok(())
}

/// The on-screen part of an element's TextPattern, if it has one with text.
#[cfg(target_os = "windows")]
unsafe fn visible_text(
    element: &windows::Win32::UI::Accessibility::IUIAutomationElement,
) -> Option<String> {
    use windows::Win32::UI::Accessibility::{IUIAutomationTextPattern, UIA_TextPatternId};

    let ranges = element
        .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        .and_then(|pattern| pattern.GetVisibleRanges())
        .ok()?;
    let mut text = String::new();
    for index in 0..ranges.Length().ok()? {
        let part = ranges
            .GetElement(index)
            .and_then(|range| range.GetText(MAX_COLLECTED_CHARS as i32));
        if let Ok(part) = part {
            text.push_str(&part.to_string());
            text.push('\n');
        }
        if text.len() >= MAX_COLLECTED_CHARS {
            break;
        }
    }
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collected(items: &[(usize, &str)]) -> Collector {
        let mut collector = Collector::default();
        for (depth, text) in items {
            collector.push_content(*depth, text);
        }
        collector
    }

    #[test]
    fn drops_repeats_of_ancestors_but_not_of_siblings() {
        let collector = collected(&[
            (0, "Mail from Ann: lunch on Friday?"),
            (1, "lunch on Friday?"),
            (1, "Ann"),
            (1, "  "),
            (1, "0"),
            (1, "0"),
        ]);
        assert_eq!(
            collector.finish(100),
            "Mail from Ann: lunch on Friday?\nAnn\n0\n0"
        );
        let wrapper = collected(&[(0, "OK"), (1, "OK"), (2, "OK")]);
        assert_eq!(wrapper.fragments.len(), 1);
    }

    #[test]
    fn truncates_around_the_focused_element() {
        let mut collector = collected(&[(0, "aaaaaaaaaa"), (0, "bbbbbbbbbb")]);
        collector.mark_focus();
        collector.push_content(0, "FOCUS");
        collector.push_content(0, "cccccccccc");
        let text = collector.finish(12);
        assert!(text.contains("FOCUS"), "{text}");
        assert_eq!(text.chars().count(), 12);

        assert_eq!(collected(&[(0, "一二三四五")]).finish(3), "一二三");
    }

    #[test]
    fn a_title_and_control_names_are_nothing_to_read() {
        let mut collector = Collector::default();
        collector.push(0, "Inbox - Mail");
        collector.push(1, "Reply");
        collector.push_content(1, "\u{fffc} ");
        assert_eq!(collector.finish(100), "");

        let mut collector = Collector::default();
        collector.push(0, "Inbox - Mail");
        collector.push_content(1, "Inbox");
        assert_eq!(collector.finish(100), "Inbox - Mail\nInbox");
    }

    #[test]
    fn a_document_hides_the_application_around_it() {
        let mut reading = Reading {
            browser: true,
            ..Reading::default()
        };
        reading.title("Page - Browser");
        reading.other.push_content(1, "Another tab");
        assert_eq!(
            reading.finish(100),
            "",
            "a browser without a page sends nothing"
        );

        let mut reading = Reading::default();
        reading.title("Page - Browser");
        reading.other.push_content(1, "Profile name");
        reading.has_document = true;
        reading.documents.push_content(2, "Dear Ann");
        assert_eq!(reading.finish(100), "Page - Browser\nDear Ann");
    }

    /// `gather` allows one reader per process, so its tests take turns.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn a_stalled_read_still_returns_what_it_collected() {
        let _turn = TURN.lock().unwrap_or_else(|error| error.into_inner());
        let text = gather(Duration::from_millis(200), |collector| {
            lock(collector)
                .other
                .push_content(0, "read before the stall");
            std::thread::sleep(Duration::from_millis(600));
            lock(collector).other.push_content(0, "too late");
        });
        assert_eq!(text, "read before the stall");
    }

    #[test]
    fn a_read_waits_for_a_running_prime() {
        let _turn = TURN.lock().unwrap_or_else(|error| error.into_inner());
        let prime = std::thread::spawn(|| {
            gather(Duration::from_secs(2), |_| {
                std::thread::sleep(Duration::from_millis(150));
            })
        });
        std::thread::sleep(Duration::from_millis(50));
        let text = gather(Duration::from_secs(2), |reading| {
            lock(reading).other.push_content(0, "read after the prime");
        });
        prime.join().unwrap();
        assert_eq!(text, "read after the prime");
    }

    /// Manual check against a window you opened yourself:
    /// `NEUROPEN_TEST_HWND=<hwnd> cargo test reads_a_real_window -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reads_a_real_window() {
        let hwnd = std::env::var("NEUROPEN_TEST_HWND")
            .expect("set NEUROPEN_TEST_HWND")
            .parse()
            .expect("window handle as a decimal number");
        // Optionally reproduce a recording: prime, then speak for a while.
        if let Ok(pause) = std::env::var("NEUROPEN_TEST_PRIME_MS") {
            let started = Instant::now();
            prime(hwnd);
            println!("prime {} ms", started.elapsed().as_millis());
            std::thread::sleep(Duration::from_millis(pause.parse().expect("milliseconds")));
        }
        let started = Instant::now();
        let text = read_window_text(hwnd);
        println!("{} ms\n{text}", started.elapsed().as_millis());
        assert!(!text.is_empty());
    }
}
