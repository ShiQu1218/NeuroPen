//! Windows UI Automation selection lookup for hotkeys and mouse gestures.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReleaseGesture {
    PlainClick,
    DragSelect { distance_px: i32 },
    DoubleClick,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct SelectionRect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl SelectionRect {
    fn right(self) -> f64 {
        self.left + self.width
    }

    fn bottom(self) -> f64 {
        self.top + self.height
    }

    fn is_visible(self) -> bool {
        self.left.is_finite()
            && self.top.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.width > 0.5
            && self.height > 0.5
    }

    fn distance_to_point(self, x: i32, y: i32) -> f64 {
        let x = x as f64;
        let y = y as f64;
        let dx = if x < self.left {
            self.left - x
        } else if x > self.right() {
            x - self.right()
        } else {
            0.0
        };
        let dy = if y < self.top {
            self.top - y
        } else if y > self.bottom() {
            y - self.bottom()
        } else {
            0.0
        };
        (dx * dx + dy * dy).sqrt()
    }
}

#[derive(Debug, Clone)]
struct SelectionDetails {
    text: String,
    rects: Vec<SelectionRect>,
}

#[derive(Debug, Clone)]
enum DetailedSelectionResult {
    Selected(SelectionDetails),
    /// Text was reported, but no visible range matched this gesture.
    Stale,
    None,
    Unavailable,
}

impl DetailedSelectionResult {
    /// A text node, its editor and its document can return different ranges.
    /// Only stop walking when the range is usable for this request.
    fn consider(&mut self, result: Self, gesture: Option<&ReleaseCandidate>) -> bool {
        match result {
            Self::Selected(details) => {
                if gesture.is_none_or(|g| {
                    selection_rects_match_gesture(&details.rects, g.drag_start, g.release_pos)
                }) {
                    *self = Self::Selected(details);
                    return true;
                }
                *self = Self::Stale;
            }
            Self::None if matches!(self, Self::Unavailable) => *self = Self::None,
            _ => {}
        }
        false
    }
}

const DRAG_DISTANCE_THRESHOLD_PX: i32 = 8;
const CLIPBOARD_PROBE_DRAG_DISTANCE_THRESHOLD_PX: i32 = 12;
const SELECTION_GESTURE_PROXIMITY_PX: f64 = 96.0;
const DOUBLE_CLICK_WINDOW_MS: u64 = 450;
const DOUBLE_CLICK_POSITION_TOLERANCE_PX: i32 = 4;
const POLL_INTERVAL_MS: u64 = 25;
const UIA_SELECTION_SEARCH_DEPTH: usize = 16;
const UIA_DESCENDANT_SEARCH_MAX_NODES: usize = 60;
const UIA_DESCENDANT_SEARCH_MAX_DEPTH: usize = 6;
const UIA_DESCENDANT_SEARCH_BUDGET_MS: u64 = 15;
const SELECTION_CANDIDATE_DELAY_MS: u64 = 90;
// Chromium can publish the accessibility tree and text layout in separate updates.
// Spend the existing 150 ms before a possible copy probe on two more reads.
const UIA_RETRY_DELAYS_MS: [u64; 2] = [50, 100];
const CLIPBOARD_PROBE_POLL_MAX_MS: u64 = 200;
const PROBE_CANCEL_DISTANCE_PX: i32 = 20;

fn combine_selection_fragments<'a>(fragments: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let combined = fragments
        .into_iter()
        .fold(String::new(), |mut acc, fragment| {
            if !fragment.is_empty() {
                acc.push_str(fragment);
            }
            acc
        });

    if combined.trim().is_empty() {
        None
    } else {
        Some(combined)
    }
}

fn classify_release_gesture(
    just_released: bool,
    drag_start: Option<(i32, i32)>,
    cursor_pos: (i32, i32),
    last_release_at: Option<&Instant>,
    last_release_pos: Option<(i32, i32)>,
) -> Option<ReleaseGesture> {
    if !just_released {
        return None;
    }

    let (cx, cy) = cursor_pos;
    let drag_distance_px = match drag_start {
        Some((sx, sy)) => (cx - sx).abs().max((cy - sy).abs()),
        None => 0,
    };
    let was_drag_select = drag_distance_px >= DRAG_DISTANCE_THRESHOLD_PX;

    if was_drag_select {
        return Some(ReleaseGesture::DragSelect {
            distance_px: drag_distance_px,
        });
    }

    let is_double_click_release = match (last_release_at, last_release_pos) {
        (Some(prev_at), Some((px, py))) => {
            prev_at.elapsed() <= Duration::from_millis(DOUBLE_CLICK_WINDOW_MS)
                && (cx - px).abs() <= DOUBLE_CLICK_POSITION_TOLERANCE_PX
                && (cy - py).abs() <= DOUBLE_CLICK_POSITION_TOLERANCE_PX
        }
        _ => false,
    };

    if is_double_click_release {
        Some(ReleaseGesture::DoubleClick)
    } else {
        Some(ReleaseGesture::PlainClick)
    }
}

fn release_gesture_name(gesture: Option<ReleaseGesture>) -> Option<&'static str> {
    match gesture {
        Some(ReleaseGesture::PlainClick) => Some("plain-click"),
        Some(ReleaseGesture::DragSelect { .. }) => Some("drag-select"),
        Some(ReleaseGesture::DoubleClick) => Some("double-click"),
        None => None,
    }
}

fn gesture_allows_clipboard_probe(gesture: ReleaseGesture) -> bool {
    match gesture {
        ReleaseGesture::DoubleClick => true,
        ReleaseGesture::DragSelect { distance_px } => {
            distance_px >= CLIPBOARD_PROBE_DRAG_DISTANCE_THRESHOLD_PX
        }
        ReleaseGesture::PlainClick => false,
    }
}

fn selection_anchor_from_rects(
    rects: &[SelectionRect],
    fallback_x: i32,
    fallback_y: i32,
) -> (i32, i32) {
    if let Some(rect) = rects.iter().rfind(|rect| rect.is_visible()) {
        (rect.right().round() as i32, rect.bottom().round() as i32)
    } else {
        (fallback_x, fallback_y)
    }
}

fn selection_rects_match_gesture(
    rects: &[SelectionRect],
    drag_start: Option<(i32, i32)>,
    release_pos: (i32, i32),
) -> bool {
    rects.iter().any(|rect| {
        let near = |(x, y)| rect.distance_to_point(x, y) <= SELECTION_GESTURE_PROXIMITY_PX;
        rect.is_visible() && (near(release_pos) || drag_start.is_some_and(near))
    })
}

/// Result of a selection poll attempt.
#[derive(Debug, Clone)]
pub enum SelectionResult {
    /// Text is selected; contains the selected string.
    Selected(String),
    /// No text is currently selected.
    None,
    /// UI Automation unavailable for this window — degrade silently.
    Unavailable,
}

/// Attempts to read the currently selected text from the focused element
/// using Windows UI Automation API.
/// Never panics; always returns a `SelectionResult`.
#[cfg(target_os = "windows")]
pub fn get_selected_text() -> SelectionResult {
    match get_selected_text_details(None) {
        DetailedSelectionResult::Selected(details) => SelectionResult::Selected(details.text),
        DetailedSelectionResult::None | DetailedSelectionResult::Stale => SelectionResult::None,
        DetailedSelectionResult::Unavailable => SelectionResult::Unavailable,
    }
}

#[cfg(target_os = "windows")]
fn get_selected_text_details(gesture: Option<&ReleaseCandidate>) -> DetailedSelectionResult {
    use std::ffi::c_void;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
        SafeArrayUnaccessData,
    };
    use windows::Win32::UI::Accessibility::*;

    unsafe fn rects_from_safearray(
        psa: *mut windows::Win32::System::Com::SAFEARRAY,
    ) -> Vec<SelectionRect> {
        if psa.is_null() {
            return Vec::new();
        }

        let lbound = match SafeArrayGetLBound(psa, 1) {
            Ok(bound) => bound,
            Err(_) => {
                let _ = SafeArrayDestroy(psa);
                return Vec::new();
            }
        };
        let ubound = match SafeArrayGetUBound(psa, 1) {
            Ok(bound) => bound,
            Err(_) => {
                let _ = SafeArrayDestroy(psa);
                return Vec::new();
            }
        };
        if ubound < lbound {
            let _ = SafeArrayDestroy(psa);
            return Vec::new();
        }

        let mut data: *mut c_void = std::ptr::null_mut();
        let mut rects = Vec::new();
        if SafeArrayAccessData(psa, &mut data).is_ok() && !data.is_null() {
            let value_count = (ubound - lbound + 1) as usize;
            let values = std::slice::from_raw_parts(data as *const f64, value_count);
            for chunk in values.chunks_exact(4) {
                let rect = SelectionRect {
                    left: chunk[0],
                    top: chunk[1],
                    width: chunk[2],
                    height: chunk[3],
                };
                if rect.is_visible() {
                    rects.push(rect);
                }
            }
            let _ = SafeArrayUnaccessData(psa);
        }
        let _ = SafeArrayDestroy(psa);
        rects
    }

    unsafe fn selection_from_text_range_array(
        selection: &IUIAutomationTextRangeArray,
    ) -> DetailedSelectionResult {
        let count = match selection.Length() {
            Ok(n) => n,
            Err(_) => return DetailedSelectionResult::None,
        };

        if count == 0 {
            return DetailedSelectionResult::None;
        }

        let mut fragments = Vec::new();
        let mut rects = Vec::new();
        for index in 0..count {
            let range: IUIAutomationTextRange = match selection.GetElement(index) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let fragment = match range.GetText(-1) {
                Ok(t) => t.to_string(),
                Err(_) => continue,
            };
            if fragment.is_empty() {
                continue;
            }
            fragments.push(fragment);
            if let Ok(psa) = range.GetBoundingRectangles() {
                rects.extend(rects_from_safearray(psa));
            }
        }

        match combine_selection_fragments(fragments.iter().map(String::as_str)) {
            Some(text) => DetailedSelectionResult::Selected(SelectionDetails { text, rects }),
            None => DetailedSelectionResult::None,
        }
    }

    unsafe fn selection_from_element(element: &IUIAutomationElement) -> DetailedSelectionResult {
        for id in [UIA_TextPatternId, UIA_TextPattern2Id] {
            if let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(id) {
                if let Ok(selection) = pattern.GetSelection() {
                    return selection_from_text_range_array(&selection);
                }
            }
        }
        DetailedSelectionResult::Unavailable
    }

    unsafe {
        let Ok(automation) =
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        else {
            return DetailedSelectionResult::Unavailable;
        };
        let Ok(walker) = automation.RawViewWalker() else {
            return DetailedSelectionResult::Unavailable;
        };

        // None denotes keyboard focus. A mouse gesture belongs to the recorded
        // endpoints, even if the pointer has moved by the time UIA responds.
        let mut origins = vec![None];
        if let Some(g) = gesture {
            origins.insert(0, Some(g.release_pos));
            if let Some(start) = g.drag_start.filter(|&pos| pos != g.release_pos) {
                origins.push(Some(start));
            }
        } else {
            origins.push(Some(get_cursor_pos()));
        }

        let mut result = DetailedSelectionResult::Unavailable;
        let mut roots = Vec::new();
        for origin in origins {
            let root = match origin {
                Some(pos) if gesture.is_some_and(|g| !g.owns_point(pos)) => continue,
                Some((x, y)) => automation.ElementFromPoint(POINT { x, y }),
                None => automation.GetFocusedElement(),
            };
            let Ok(root) = root else { continue };
            let mut current = root.clone();
            for _ in 0..UIA_SELECTION_SEARCH_DEPTH {
                if result.consider(selection_from_element(&current), gesture) {
                    return result;
                }
                let Ok(parent) = walker.GetParentElement(&current) else {
                    break;
                };
                current = parent;
            }
            roots.push(root);
        }

        // Some editors put TextPattern below the focused container. Share a
        // single budget across roots and include siblings of the first child.
        let deadline = Instant::now() + Duration::from_millis(UIA_DESCENDANT_SEARCH_BUDGET_MS);
        let mut queue: std::collections::VecDeque<_> = roots
            .iter()
            .filter_map(|root| {
                walker
                    .GetFirstChildElement(root)
                    .ok()
                    .map(|child| (child, 1))
            })
            .collect();
        for _ in 0..UIA_DESCENDANT_SEARCH_MAX_NODES {
            let Some((element, depth)) = queue.pop_front() else {
                break;
            };
            if Instant::now() >= deadline {
                break;
            }
            if result.consider(selection_from_element(&element), gesture) {
                return result;
            }
            if let Ok(next) = walker.GetNextSiblingElement(&element) {
                queue.push_back((next, depth));
            }
            if depth < UIA_DESCENDANT_SEARCH_MAX_DEPTH {
                if let Ok(child) = walker.GetFirstChildElement(&element) {
                    queue.push_back((child, depth + 1));
                }
            }
        }
        result
    }
}

#[cfg(not(target_os = "windows"))]
pub fn get_selected_text() -> SelectionResult {
    SelectionResult::Unavailable
}

/// Initialize COM for the current thread. Must be called once from
/// any thread that will use `get_selected_text()`.
#[cfg(target_os = "windows")]
pub fn init_com() {
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn init_com() {}

/// Get current cursor position (x, y).
#[cfg(target_os = "windows")]
fn get_cursor_pos() -> (i32, i32) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        (pt.x, pt.y)
    }
}

#[cfg(target_os = "windows")]
fn is_cursor_over_current_process_window(x: i32, y: i32) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, WindowFromPoint};

    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        if hwnd.0.is_null() {
            return false;
        }

        let mut owner_pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut owner_pid));
        owner_pid != 0 && owner_pid == GetCurrentProcessId()
    }
}

#[cfg(not(target_os = "windows"))]
fn is_cursor_over_current_process_window(_x: i32, _y: i32) -> bool {
    false
}

// Only passive detection is suspended; explicit hotkey selection remains available.
fn covers_monitor(window: (i32, i32, i32, i32), monitor: (i32, i32, i32, i32)) -> bool {
    monitor.2 > monitor.0
        && monitor.3 > monitor.1
        && window.0 <= monitor.0
        && window.1 <= monitor.1
        && window.2 >= monitor.2
        && window.3 >= monitor.3
}

fn should_suspend_for_window(
    cursor_hidden: bool,
    maximized: bool,
    window: (i32, i32, i32, i32),
    monitor: (i32, i32, i32, i32),
) -> bool {
    // Maximized desktop apps can cover the monitor (auto-hidden taskbar), and
    // browsers may briefly hide the cursor. Neither makes them a fullscreen game.
    // Do not clear an in-progress selection gesture in those windows.
    cursor_hidden && !maximized && covers_monitor(window, monitor)
}

#[cfg(target_os = "windows")]
fn should_suspend_passive_selection() -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorInfo, GetForegroundWindow, GetWindowRect, IsZoomed, CURSORINFO, CURSOR_SHOWING,
    };

    unsafe {
        let mut cursor = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let cursor_hidden =
            GetCursorInfo(&mut cursor).is_ok() && (cursor.flags.0 & CURSOR_SHOWING.0) == 0;
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut rect = RECT::default();
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetWindowRect(hwnd, &mut rect).is_err()
            || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
                .as_bool()
        {
            return false;
        }
        let monitor = info.rcMonitor;
        should_suspend_for_window(
            cursor_hidden,
            IsZoomed(hwnd).as_bool(),
            (rect.left, rect.top, rect.right, rect.bottom),
            (monitor.left, monitor.top, monitor.right, monitor.bottom),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MouseHookEventKind {
    LeftDown,
    LeftUp,
}

#[derive(Debug, Clone, Copy)]
struct MouseHookEvent {
    kind: MouseHookEventKind,
    x: i32,
    y: i32,
    foreground: isize,
    input_generation: u64,
}

#[derive(Debug, Clone, Copy)]
struct ReleaseCandidate {
    gesture: ReleaseGesture,
    drag_start: Option<(i32, i32)>,
    release_pos: (i32, i32),
    foreground: isize,
    input_generation: u64,
    ready_at: Instant,
    retries: usize,
    probe_allowed: bool,
}

impl ReleaseCandidate {
    #[cfg(target_os = "windows")]
    fn owns_point(&self, (x, y): (i32, i32)) -> bool {
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, WindowFromPoint, GA_ROOT};
        unsafe {
            GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT).0 as isize == self.foreground
        }
    }

    fn is_current(&self) -> bool {
        self.input_generation == user_input_generation()
            && crate::window_focus::is_foreground_hwnd(self.foreground)
    }

    fn retry_after_miss(&mut self, stale: bool) -> bool {
        // A later empty response must never turn rejected geometry into a copy.
        if stale {
            self.probe_allowed = false;
        }
        let Some(&delay) = UIA_RETRY_DELAYS_MS.get(self.retries) else {
            return false;
        };
        self.retries += 1;
        self.ready_at = Instant::now() + Duration::from_millis(delay);
        true
    }
}

#[derive(Debug)]
struct MouseGestureState {
    left_down: bool,
    drag_start: Option<(i32, i32)>,
    last_release_at: Option<Instant>,
    last_release_pos: Option<(i32, i32)>,
    cursor_pos: (i32, i32),
}

impl MouseGestureState {
    fn new(initial_cursor_pos: (i32, i32)) -> Self {
        Self {
            left_down: false,
            drag_start: None,
            last_release_at: None,
            last_release_pos: None,
            cursor_pos: initial_cursor_pos,
        }
    }

    fn handle_event(&mut self, event: MouseHookEvent) -> Option<ReleaseCandidate> {
        self.cursor_pos = (event.x, event.y);
        match event.kind {
            MouseHookEventKind::LeftDown => {
                self.left_down = true;
                self.drag_start = if is_cursor_over_current_process_window(event.x, event.y) {
                    None
                } else {
                    Some((event.x, event.y))
                };
                None
            }
            MouseHookEventKind::LeftUp => {
                let was_down = self.left_down;
                self.left_down = false;
                if !was_down || is_cursor_over_current_process_window(event.x, event.y) {
                    self.drag_start = None;
                    return None;
                }

                let release_pos = (event.x, event.y);
                let gesture = classify_release_gesture(
                    true,
                    self.drag_start,
                    release_pos,
                    self.last_release_at.as_ref(),
                    self.last_release_pos,
                )?;
                let now = Instant::now();
                let candidate = ReleaseCandidate {
                    gesture,
                    drag_start: self.drag_start,
                    release_pos,
                    foreground: event.foreground,
                    input_generation: event.input_generation,
                    ready_at: now + Duration::from_millis(SELECTION_CANDIDATE_DELAY_MS),
                    retries: 0,
                    probe_allowed: gesture_allows_clipboard_probe(gesture),
                };
                self.drag_start = None;
                self.last_release_at = Some(now);
                self.last_release_pos = Some(release_pos);
                Some(candidate)
            }
        }
    }
}

#[cfg(target_os = "windows")]
static MOUSE_HOOK_SENDER: std::sync::OnceLock<
    std::sync::Mutex<std::sync::mpsc::Sender<MouseHookEvent>>,
> = std::sync::OnceLock::new();

/// Counts key presses and clicks made by the user. Undo compares this number to detect
/// that the text before the cursor may have changed; which key was pressed is not kept.
static USER_INPUT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn user_input_generation() -> u64 {
    USER_INPUT_GENERATION.load(std::sync::atomic::Ordering::SeqCst)
}

#[cfg(target_os = "windows")]
fn note_user_input() {
    USER_INPUT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Counts physical key presses. Alt combinations arrive as WM_SYSKEYDOWN and are ignored,
/// so the undo hotkey itself does not count; neither do keys sent by programs.
#[cfg(target_os = "windows")]
unsafe extern "system" fn low_level_keyboard_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, WM_KEYDOWN,
    };

    if code >= 0 && wparam.0 as u32 == WM_KEYDOWN {
        let hook = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let is_injected = hook.flags.0 & LLKHF_INJECTED.0 != 0;
        // Shift, Ctrl, Alt and Win do not change text on their own.
        let is_modifier = matches!(hook.vkCode, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5);
        if !is_injected && !is_modifier {
            note_user_input();
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn low_level_mouse_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetForegroundWindow, MSLLHOOKSTRUCT, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_MBUTTONDOWN, WM_RBUTTONDOWN,
    };

    if code >= 0 {
        let message = wparam.0 as u32;
        if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            note_user_input();
        }
        let kind = match message {
            WM_LBUTTONDOWN => Some(MouseHookEventKind::LeftDown),
            WM_LBUTTONUP => Some(MouseHookEventKind::LeftUp),
            _ => None,
        };
        if let Some(kind) = kind {
            let hook = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            if let Some(sender) = MOUSE_HOOK_SENDER.get() {
                if let Ok(sender) = sender.lock() {
                    let _ = sender.send(MouseHookEvent {
                        kind,
                        x: hook.pt.x,
                        y: hook.pt.y,
                        foreground: GetForegroundWindow().0 as isize,
                        input_generation: user_input_generation(),
                    });
                }
            }
        }
    }

    CallNextHookEx(
        windows::Win32::UI::WindowsAndMessaging::HHOOK::default(),
        code,
        wparam,
        lparam,
    )
}

#[cfg(target_os = "windows")]
fn start_input_hook_thread(sender: std::sync::mpsc::Sender<MouseHookEvent>) {
    let _ = MOUSE_HOOK_SENDER.set(std::sync::Mutex::new(sender));
    std::thread::spawn(move || {
        use windows::Win32::Foundation::{HINSTANCE, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetMessageW, SetWindowsHookExW, MSG, WH_KEYBOARD_LL, WH_MOUSE_LL,
        };

        unsafe {
            let hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(low_level_mouse_proc),
                HINSTANCE::default(),
                0,
            );
            if hook.is_err() {
                eprintln!("[selection] Failed to install WH_MOUSE_LL hook: {hook:?}");
                return;
            }
            let hook = SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(low_level_keyboard_proc),
                HINSTANCE::default(),
                0,
            );
            if hook.is_err() {
                eprintln!("[selection] Failed to install WH_KEYBOARD_LL hook: {hook:?}");
            }

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {}
        }
    });
}

/// Keep copy probes limited to Chromium/Electron windows.
#[cfg(target_os = "windows")]
fn is_chromium_editor_window(hwnd: isize) -> bool {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(HWND(hwnd as *mut _), &mut buf) };
    buf[..len as usize]
        .iter()
        .copied()
        .eq("Chrome_WidgetWin_1".encode_utf16())
}

/// Returns true while the key is physically or virtually held down.
#[cfg(target_os = "windows")]
pub fn is_key_held(virtual_key: i32) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    unsafe { (GetAsyncKeyState(virtual_key) as u16 & 0x8000) != 0 }
}

#[cfg(not(target_os = "windows"))]
pub fn is_key_held(_virtual_key: i32) -> bool {
    false
}

/// Returns true if any modifier key (Shift, Ctrl, Alt, Win) is currently held.
/// Synthetic keys sent while the user holds a physical modifier turn into another
/// shortcut and can corrupt the user's key state.
pub fn is_any_modifier_held() -> bool {
    [0x10, 0x11, 0x12, 0x5B, 0x5C].into_iter().any(is_key_held)
}

#[cfg(target_os = "windows")]
fn near_release((x, y): (i32, i32)) -> bool {
    let (cx, cy) = get_cursor_pos();
    (cx - x).abs() <= PROBE_CANCEL_DISTANCE_PX && (cy - y).abs() <= PROBE_CANCEL_DISTANCE_PX
}

/// Reads the selection of editors whose UIA tree is inaccessible by sending a copy
/// shortcut. Never creates undo history.
#[cfg(target_os = "windows")]
fn clipboard_probe_selection(candidate: &ReleaseCandidate) -> Option<String> {
    crate::clipboard::probe_copied_text(
        || {
            // The clipboard lock and snapshot can take time.
            candidate.is_current()
                && candidate.owns_point(candidate.release_pos)
                && near_release(candidate.release_pos)
                && !is_any_modifier_held()
                && crate::injection::send_copy_shortcut().is_ok()
        },
        Duration::from_millis(CLIPBOARD_PROBE_POLL_MAX_MS),
    )
}

#[cfg(target_os = "windows")]
#[derive(PartialEq)]
struct QuickActionSelection {
    text: String,
    anchor: (i32, i32),
}

#[cfg(target_os = "windows")]
fn emit_selection_changed(
    app: &tauri::AppHandle,
    selection: Option<&QuickActionSelection>,
    cursor_pos: (i32, i32),
    gesture: Option<ReleaseGesture>,
    source: Option<&str>,
) {
    use tauri::Emitter;

    let payload = serde_json::json!({
        "has_selection": selection.is_some(),
        "text": selection.map(|s| &s.text),
        "cursor_x": cursor_pos.0,
        "cursor_y": cursor_pos.1,
        "anchor_x": selection.map(|s| s.anchor.0),
        "anchor_y": selection.map(|s| s.anchor.1),
        "release_gesture": release_gesture_name(gesture),
        "suppressed_by_plain_click": gesture == Some(ReleaseGesture::PlainClick),
        "hide_immediately": selection.is_none(),
        "selection_source": source
    });
    let _ = app.emit("neuropen://selection-changed", payload);
}

#[cfg(target_os = "windows")]
pub fn start_selection_watcher(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let (mouse_tx, mouse_rx) = std::sync::mpsc::channel::<MouseHookEvent>();
        start_input_hook_thread(mouse_tx);

        let mut mouse_state = MouseGestureState::new(get_cursor_pos());
        let mut pending_candidate: Option<ReleaseCandidate> = None;
        let mut last_emitted = None;

        loop {
            std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));

            // Never queue high-rate mouse movement. Sample only for probe cancellation.
            if should_suspend_passive_selection() {
                for _ in mouse_rx.try_iter() {}
                mouse_state = MouseGestureState::new(get_cursor_pos());
                pending_candidate = None;
                if last_emitted.take().is_some() {
                    emit_selection_changed(&app, None, mouse_state.cursor_pos, None, None);
                }
                continue;
            }

            for event in mouse_rx.try_iter() {
                if matches!(event.kind, MouseHookEventKind::LeftDown) {
                    pending_candidate = None;
                }

                if let Some(candidate) = mouse_state.handle_event(event) {
                    pending_candidate = Some(candidate);
                }
            }

            let Some(mut candidate) = pending_candidate.take() else {
                continue;
            };
            let release_pos = candidate.release_pos;
            if candidate.probe_allowed
                && (!near_release(release_pos)
                    || (is_key_held(0x11) && (is_key_held(0x43) || is_key_held(0x2D))))
            {
                candidate.probe_allowed = false;
            }
            if Instant::now() < candidate.ready_at {
                pending_candidate = Some(candidate);
                continue;
            }

            let plain_click = candidate.gesture == ReleaseGesture::PlainClick;
            let mut source = None;
            let selection = if plain_click || !candidate.is_current() {
                None
            } else {
                let result = get_selected_text_details(Some(&candidate));
                match result {
                    DetailedSelectionResult::Selected(details) => {
                        let anchor = selection_anchor_from_rects(
                            &details.rects,
                            release_pos.0,
                            release_pos.1,
                        );
                        source = Some("uia");
                        Some(QuickActionSelection {
                            text: details.text,
                            anchor,
                        })
                    }
                    miss => {
                        let stale = matches!(miss, DetailedSelectionResult::Stale);
                        if candidate.retry_after_miss(stale) {
                            pending_candidate = Some(candidate);
                            continue;
                        }
                        if candidate.probe_allowed
                            && is_chromium_editor_window(candidate.foreground)
                        {
                            source = Some("clipboard");
                            clipboard_probe_selection(&candidate).map(|text| QuickActionSelection {
                                text,
                                anchor: release_pos,
                            })
                        } else {
                            source = stale.then_some("uia-stale");
                            None
                        }
                    }
                }
            };

            // Another click, keystroke or focus change can arrive during a UIA call.
            let selection = selection.filter(|_| candidate.is_current());
            if selection != last_emitted {
                emit_selection_changed(
                    &app,
                    selection.as_ref(),
                    release_pos,
                    Some(candidate.gesture),
                    source,
                );
                last_emitted = selection;
            }
        }
    });
}

#[cfg(not(target_os = "windows"))]
pub fn start_selection_watcher(_app: tauri::AppHandle) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passive_selection_remains_available_in_fullscreen_editors() {
        let monitor = (0, 0, 1920, 1080);
        assert!(!should_suspend_for_window(false, false, monitor, monitor));
        // Maximized borders can extend beyond a monitor with a hidden taskbar.
        assert!(!should_suspend_for_window(
            false,
            true,
            (-8, -8, 1928, 1088),
            monitor
        ));
        assert!(!should_suspend_for_window(
            true,
            false,
            (100, 100, 1500, 900),
            monitor
        ));
        assert!(should_suspend_for_window(true, false, monitor, monitor));
        let secondary = (-1920, 0, 0, 1080);
        assert!(!should_suspend_for_window(
            false, false, secondary, secondary
        ));
        assert!(should_suspend_for_window(true, false, secondary, secondary));
    }

    #[test]
    fn maximized_browser_keeps_selection_during_cursor_visibility_changes() {
        for monitor in [(0, 0, 1920, 1080), (-1920, 0, 0, 1080)] {
            let maximized_rect = (monitor.0 - 8, monitor.1 - 8, monitor.2 + 8, monitor.3 + 8);
            for hidden in [false, true, false] {
                assert!(!should_suspend_for_window(
                    hidden,
                    true,
                    maximized_rect,
                    monitor
                ));
                assert!(!should_suspend_for_window(hidden, true, monitor, monitor));
            }
            // Borderless games with a hidden cursor still avoid UIA probing.
            assert!(should_suspend_for_window(true, false, monitor, monitor));
        }
    }

    #[test]
    fn fullscreen_detection_handles_secondary_monitors_and_windowed_apps() {
        assert!(covers_monitor((0, 0, 1920, 1080), (0, 0, 1920, 1080)));
        assert!(covers_monitor((-1920, 0, 0, 1080), (-1920, 0, 0, 1080)));
        assert!(!covers_monitor((100, 100, 1500, 900), (0, 0, 1920, 1080)));
        // Maximized windows leave space for the taskbar and remain supported.
        assert!(!covers_monitor((-8, -8, 1928, 1048), (0, 0, 1920, 1080)));
        assert!(!covers_monitor((0, 0, 1920, 1080), (0, 0, 0, 0)));
    }

    #[test]
    fn selection_result_keeps_non_empty_later_fragments() {
        let combined = combine_selection_fragments(["", "selected text", ""]);
        assert_eq!(combined.as_deref(), Some("selected text"));
    }

    #[test]
    fn classify_release_gesture_detects_drag() {
        let gesture = classify_release_gesture(true, Some((100, 100)), (120, 102), None, None);
        assert_eq!(
            gesture,
            Some(ReleaseGesture::DragSelect { distance_px: 20 })
        );
    }

    #[test]
    fn classify_release_gesture_detects_plain_click() {
        let gesture = classify_release_gesture(true, Some((100, 100)), (101, 102), None, None);
        assert_eq!(gesture, Some(ReleaseGesture::PlainClick));
    }

    #[test]
    fn classify_release_gesture_detects_double_click() {
        let now = std::time::Instant::now();
        let previous = now
            .checked_sub(std::time::Duration::from_millis(200))
            .unwrap();
        let gesture = classify_release_gesture(
            true,
            Some((100, 100)),
            (101, 101),
            Some(&previous),
            Some((100, 100)),
        );
        assert_eq!(gesture, Some(ReleaseGesture::DoubleClick));
    }

    #[test]
    fn clipboard_probe_ignores_tiny_drag_drift() {
        let gesture =
            classify_release_gesture(true, Some((100, 100)), (104, 100), None, None).unwrap();

        assert_eq!(gesture, ReleaseGesture::PlainClick);
        assert!(!gesture_allows_clipboard_probe(gesture));
    }

    #[test]
    fn clipboard_probe_allows_deliberate_drag_and_double_click() {
        assert!(gesture_allows_clipboard_probe(ReleaseGesture::DragSelect {
            distance_px: CLIPBOARD_PROBE_DRAG_DISTANCE_THRESHOLD_PX
        }));
        assert!(gesture_allows_clipboard_probe(ReleaseGesture::DoubleClick));
        assert!(!gesture_allows_clipboard_probe(ReleaseGesture::PlainClick));
    }

    fn drag_candidate() -> ReleaseCandidate {
        ReleaseCandidate {
            gesture: ReleaseGesture::DragSelect { distance_px: 120 },
            drag_start: Some((100, 110)),
            release_pos: (220, 110),
            foreground: 1,
            input_generation: 0,
            ready_at: Instant::now(),
            retries: 0,
            probe_allowed: true,
        }
    }

    fn selected(text: &str, rects: Vec<SelectionRect>) -> DetailedSelectionResult {
        DetailedSelectionResult::Selected(SelectionDetails {
            text: text.into(),
            rects,
        })
    }

    #[test]
    fn search_continues_past_unlaid_out_text_and_unrelated_selections() {
        let drag = drag_candidate();
        let near = SelectionRect {
            left: 100.0,
            top: 100.0,
            width: 120.0,
            height: 20.0,
        };
        let far = SelectionRect { top: 900.0, ..near };
        let mut result = DetailedSelectionResult::Unavailable;
        assert!(!result.consider(selected("editor", vec![]), Some(&drag)));
        assert!(!result.consider(selected("old", vec![far]), Some(&drag)));
        assert!(!result.consider(DetailedSelectionResult::None, Some(&drag)));
        assert!(matches!(result, DetailedSelectionResult::Stale));
        assert!(result.consider(selected("document", vec![near]), Some(&drag)));
        let DetailedSelectionResult::Selected(details) = result else {
            panic!("expected the visible document range");
        };
        assert_eq!(details.text, "document");
        assert_eq!(
            selection_anchor_from_rects(&details.rects, 0, 0),
            (220, 120)
        );
    }

    #[test]
    fn hotkey_still_accepts_text_without_pointer_geometry() {
        let mut result = DetailedSelectionResult::Unavailable;
        assert!(result.consider(selected("hotkey", vec![]), None));
    }

    #[test]
    fn retries_are_bounded_and_never_copy_after_rejected_geometry() {
        let mut drag = drag_candidate();
        assert!(drag.retry_after_miss(false)); // Tree not ready yet.
        assert!(drag.retry_after_miss(true)); // Text available, layout pending.
        assert!(!drag.retry_after_miss(false));
        assert!(!drag.probe_allowed);

        let mut inaccessible = drag_candidate();
        assert!(inaccessible.retry_after_miss(false));
        assert!(inaccessible.retry_after_miss(false));
        assert!(!inaccessible.retry_after_miss(false));
        assert!(inaccessible.probe_allowed);
    }

    #[test]
    fn selection_geometry_requires_visible_rects_near_gesture() {
        let rects = [SelectionRect {
            left: 100.0,
            top: 100.0,
            width: 120.0,
            height: 20.0,
        }];

        assert!(selection_rects_match_gesture(
            &rects,
            Some((95, 110)),
            (220, 120)
        ));
        assert!(!selection_rects_match_gesture(
            &rects,
            Some((800, 800)),
            (900, 900)
        ));
        assert!(!selection_rects_match_gesture(
            &[SelectionRect {
                left: 100.0,
                top: 100.0,
                width: 0.0,
                height: 20.0,
            }],
            Some((100, 100)),
            (100, 100)
        ));
    }

    #[test]
    fn selection_anchor_uses_last_visible_rect() {
        let rects = [
            SelectionRect {
                left: 10.0,
                top: 20.0,
                width: 50.0,
                height: 15.0,
            },
            SelectionRect {
                left: 100.0,
                top: 60.0,
                width: 40.0,
                height: 20.0,
            },
        ];

        assert_eq!(selection_anchor_from_rects(&rects, 0, 0), (140, 80));
    }
}
