mod audio_capture;
mod clipboard;
mod commands;
mod file_transcription;
mod history;
mod hotkey;
mod injection;
mod llm;
mod mode_router;
mod model_download;
mod preference_learning;
mod screen_context;
mod screenshot;
mod selection;
mod stt;
mod tts;
mod tts_kokoro;
mod tts_models;
mod undo;
mod window_focus;

use commands::attachment_commands::{
    load_attachments_from_paths, pick_attachments, record_native_drop_paths,
};
use commands::history_commands::{
    history_clear, history_delete, history_list, history_save, history_search,
    history_toggle_favorite,
};
use commands::llm_commands::{
    call_llm, call_llm_text, call_llm_with_images, cancel_llm_request, clear_conversation,
    list_available_llm_models,
};
use commands::media_commands::{take_screenshot_region, tts_speak, tts_stop};
use commands::preference_commands::{
    preference_clear_all, preference_clear_summary, preference_get_summary,
    preference_list_summaries, preference_rate_result,
};
use commands::stt_commands::{
    cancel_local_stt_download, delete_local_stt_model, get_stt_capabilities, has_api_key,
    has_stt_api_key, install_local_stt_model, list_audio_devices, list_local_stt_models,
    set_api_key, set_audio_device, set_stt_api_key,
};
use commands::tts_commands::{
    cancel_local_tts_download, delete_local_tts_model, install_local_tts_model,
    list_local_tts_models, select_local_tts_model,
};
use serde::Serialize;
use std::io::ErrorKind;
use std::sync::Mutex;
#[cfg(desktop)]
use tauri::menu::{Menu, MenuItem};
#[cfg(desktop)]
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Listener, Manager};

// ── Tauri command return types ──────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct SelectionInfo {
    pub has_selection: bool,
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusInfo {
    pub hwnd: isize,
    pub session_id: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredHotkeys {
    pub trigger_hotkey: String,
    pub trigger_persisted: bool,
    pub screenshot_hotkey: String,
    pub screenshot_persisted: bool,
    pub dialog_hotkey: String,
    pub dialog_persisted: bool,
}

static RUNTIME_STT_CONFIG: Mutex<Option<stt::SttConfig>> = Mutex::new(None);
/// Covers the runtime registration plus persistence/rollback sequence for all
/// mutable shortcuts. The plugin-level lock handles register state; this outer
/// lock also prevents a second command from persisting an interleaved value.
static HOTKEY_COMMAND_LOCK: Mutex<()> = Mutex::new(());
#[cfg(target_os = "windows")]
static SINGLE_INSTANCE_GUARD: Mutex<Option<std::net::TcpListener>> = Mutex::new(None);

fn runtime_stt_config() -> Option<stt::SttConfig> {
    RUNTIME_STT_CONFIG
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
}

#[cfg(target_os = "windows")]
fn acquire_single_instance_lock() -> Result<(), String> {
    // Bind a localhost guard port for the process lifetime.
    // If another instance is already running, the address will already be in use.
    const SINGLE_INSTANCE_ADDR: &str = "127.0.0.1:48173";
    let listener = std::net::TcpListener::bind(SINGLE_INSTANCE_ADDR).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AddrInUse {
            "NeuroPen is already running.".to_string()
        } else {
            format!("Failed to acquire single-instance lock: {e}")
        }
    })?;
    let _ = listener.set_nonblocking(true);

    let mut guard = SINGLE_INSTANCE_GUARD
        .lock()
        .map_err(|e| format!("Failed to store single-instance guard: {e}"))?;
    *guard = Some(listener);
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn acquire_single_instance_lock() -> Result<(), String> {
    Ok(())
}

// ── Tauri commands exposed to the frontend ──────────────────────────────

/// Lock the current foreground window and cache the clipboard for the resulting
/// selection/preview session. A rich clipboard is recorded as non-restorable;
/// later paste then fails safely rather than erasing it.
#[tauri::command]
fn lock_window() -> Result<FocusInfo, String> {
    let lock = window_focus::lock_foreground_window();
    clipboard::cache_clipboard_for_session(lock.session_id)?;
    Ok(FocusInfo {
        hwnd: lock.hwnd,
        session_id: lock.session_id,
    })
}

/// Read current text selection via UI Automation.
#[tauri::command]
fn get_selection() -> SelectionInfo {
    match selection::get_selected_text() {
        selection::SelectionResult::Selected(text) => SelectionInfo {
            has_selection: true,
            text: Some(text),
        },
        selection::SelectionResult::None | selection::SelectionResult::Unavailable => {
            SelectionInfo {
                has_selection: false,
                text: None,
            }
        }
    }
}

/// Inject text into the locked foreground window.
#[tauri::command]
fn inject_text(
    text: String,
    record_for_undo: bool,
    session_id: Option<u64>,
    request_id: Option<String>,
) -> Result<(), String> {
    let session_id = resolve_focus_session(session_id, request_id.as_deref())?;
    injection::inject_text_with_undo_for_session(&text, record_for_undo, session_id)
        .map_err(|e| e.to_string())
}

/// Verify that the foreground window hasn't changed since locking.
#[tauri::command]
fn verify_focus(session_id: Option<u64>, request_id: Option<String>) -> bool {
    request_id
        .as_deref()
        .filter(|request_id| !request_id.trim().is_empty())
        .map(window_focus::verify_focus_for_request)
        .unwrap_or_else(|| window_focus::verify_focus_for_session(session_id))
}

/// Restore focus to the locked foreground window (for Replace from Preview Window).
#[tauri::command]
fn restore_focus(session_id: Option<u64>, request_id: Option<String>) -> bool {
    request_id
        .as_deref()
        .filter(|request_id| !request_id.trim().is_empty())
        .map(window_focus::restore_focus_for_request)
        .unwrap_or_else(|| window_focus::restore_focus_for_session(session_id))
}

/// Get current foreground window title.
#[tauri::command]
fn get_foreground_window_title() -> String {
    window_focus::get_foreground_window_title()
}

/// Write text to clipboard (for "Copy" button in Preview Window).
#[tauri::command]
fn copy_to_clipboard(text: String) -> Result<(), String> {
    clipboard::replace_clipboard_intentionally(&text)
}

/// Restore clipboard to its original content.
#[tauri::command]
fn restore_clipboard(session_id: Option<u64>, request_id: Option<String>) -> Result<(), String> {
    let session_id =
        if let Some(request_id) = request_id.as_deref().filter(|id| !id.trim().is_empty()) {
            Some(
                window_focus::request_session_id(request_id)
                    .ok_or_else(|| "找不到此請求的輸入目標，已略過剪貼簿還原".to_string())?,
            )
        } else {
            session_id
        };
    clipboard::restore_clipboard_for_session(session_id)
}

/// Associate a preview/LLM request with the exact focus-lock session that
/// created it. A late request cannot resolve to a newer foreground window.
#[tauri::command]
fn bind_focus_session(
    request_id: String,
    session_id: Option<u64>,
    source_request_id: Option<String>,
) -> Result<(), String> {
    window_focus::bind_request_to_session(&request_id, session_id, source_request_id.as_deref())
}

/// True while the request can still be delivered to the window it was started from.
#[tauri::command]
fn has_focus_session(request_id: String) -> bool {
    window_focus::is_request_current(&request_id)
}

fn resolve_focus_session(session_id: Option<u64>, request_id: Option<&str>) -> Result<u64, String> {
    if let Some(request_id) = request_id.filter(|id| !id.trim().is_empty()) {
        return window_focus::request_session_id(request_id)
            .ok_or_else(|| "找不到此請求的輸入目標，請重新開始".to_string());
    }
    session_id
        .or_else(clipboard::cached_session_id)
        .ok_or_else(|| "找不到輸入目標工作階段，請重新開始".to_string())
}

/// Start microphone audio capture.
#[tauri::command]
fn start_recording(app: tauri::AppHandle) -> Result<(), String> {
    stt::start_recording(app, runtime_stt_config())
}

#[tauri::command]
fn cancel_recording(app: tauri::AppHandle) -> Result<(), String> {
    stt::cancel_recording(app)
}

/// Stop microphone audio capture and transcribe via the selected engine.
#[tauri::command]
fn stop_recording(
    app: tauri::AppHandle,
    engine: stt::SttEngine,
    model_path: String,
) -> Result<(), String> {
    let config = runtime_stt_config().unwrap_or_else(|| stt::SttConfig {
        engine,
        model_path,
        language: "auto".to_string(),
        vocabulary: Vec::new(),
    });
    stt::stop_recording(app, config)
}

#[tauri::command]
fn retry_transcription(app: tauri::AppHandle) -> Result<(), String> {
    let config = runtime_stt_config().ok_or("尚未設定語音辨識引擎")?;
    stt::retry_transcription(app, config)
}

#[tauri::command]
async fn start_file_transcription(
    app: tauri::AppHandle,
    allow_cloud: bool,
) -> Result<(), file_transcription::JobError> {
    file_transcription::start(app, runtime_stt_config(), allow_cloud).await
}

#[tauri::command]
fn cancel_file_transcription() {
    file_transcription::cancel();
}

#[tauri::command]
fn get_file_transcription() -> file_transcription::Snapshot {
    file_transcription::snapshot()
}

#[tauri::command]
async fn save_file_transcript(format: String) -> Result<bool, file_transcription::JobError> {
    file_transcription::save(&format).await
}

#[tauri::command]
fn discard_failed_recording() {
    stt::discard_failed_recording();
}

#[tauri::command]
fn set_runtime_stt_config(
    engine: stt::SttEngine,
    model_path: String,
    stt_language: Option<String>,
    vocabulary: Option<Vec<String>>,
) -> Result<(), String> {
    let mut guard = RUNTIME_STT_CONFIG
        .lock()
        .map_err(|e| format!("Failed to lock STT runtime config: {e}"))?;
    *guard = Some(stt::SttConfig {
        engine,
        model_path,
        language: stt_language.unwrap_or_else(|| "auto".to_string()),
        vocabulary: vocabulary.unwrap_or_default(),
    });
    Ok(())
}

const WINDOWS_RUN_KEY_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const WINDOWS_RUN_VALUE_NAME: &str = "NeuroPen";

#[cfg(target_os = "windows")]
fn set_windows_launch_on_startup(enabled: bool) -> Result<(), String> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);

    if enabled {
        let (run_key, _) = hkcu
            .create_subkey(WINDOWS_RUN_KEY_PATH)
            .map_err(|e| format!("Failed to open Run key: {e}"))?;
        let exe =
            std::env::current_exe().map_err(|e| format!("Failed to get current exe path: {e}"))?;
        let value = format!("\"{}\"", exe.display());
        run_key
            .set_value(WINDOWS_RUN_VALUE_NAME, &value)
            .map_err(|e| format!("Failed to set Run key value: {e}"))?;
    } else {
        match hkcu.open_subkey_with_flags(WINDOWS_RUN_KEY_PATH, KEY_WRITE) {
            Ok(run_key) => {
                if let Err(e) = run_key.delete_value(WINDOWS_RUN_VALUE_NAME) {
                    if e.kind() != ErrorKind::NotFound {
                        return Err(format!("Failed to delete Run key value: {e}"));
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => { /* key doesn't exist, nothing to delete */
            }
            Err(e) => return Err(format!("Failed to open Run key: {e}")),
        }
    }

    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn set_windows_launch_on_startup(_enabled: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
fn get_windows_launch_on_startup() -> Result<bool, String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let run_key = match hkcu.open_subkey(WINDOWS_RUN_KEY_PATH) {
        Ok(key) => key,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("Failed to open Run key: {e}")),
    };

    match run_key.get_value::<String, _>(WINDOWS_RUN_VALUE_NAME) {
        Ok(value) => Ok(!value.trim().is_empty()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("Failed to read Run key value: {e}")),
    }
}

#[cfg(not(target_os = "windows"))]
fn get_windows_launch_on_startup() -> Result<bool, String> {
    Ok(false)
}

#[tauri::command]
fn set_launch_on_startup(enabled: bool) -> Result<(), String> {
    set_windows_launch_on_startup(enabled)
}

#[tauri::command]
fn get_launch_on_startup() -> Result<bool, String> {
    get_windows_launch_on_startup()
}

/// Route a completed STT transcript to determine the operating mode.
#[tauri::command]
fn route_transcript(
    transcript: String,
    selected_text: Option<String>,
    wake_word: String,
    incognito: bool,
) -> mode_router::RouteResult {
    mode_router::build_route_result(&transcript, selected_text, &wake_word, incognito)
}

/// Change the global trigger hotkey at runtime.
#[tauri::command]
fn change_hotkey(app: tauri::AppHandle, hotkey_str: String) -> Result<(), String> {
    apply_hotkey_change(
        &app,
        "trigger",
        &hotkey_str,
        hotkey::current_trigger_hotkey,
        hotkey::change_trigger,
        hotkey::clear_trigger,
        hotkey::persist_trigger_hotkey,
    )
}

/// Change the screenshot hotkey at runtime.
#[tauri::command]
fn change_screenshot_hotkey(app: tauri::AppHandle, hotkey_str: String) -> Result<(), String> {
    apply_hotkey_change(
        &app,
        "screenshot",
        &hotkey_str,
        hotkey::current_screenshot_hotkey,
        hotkey::change_screenshot,
        hotkey::clear_screenshot,
        hotkey::persist_screenshot_hotkey,
    )
}

/// Change the assistant dialog hotkey at runtime.
#[tauri::command]
fn change_dialog_hotkey(app: tauri::AppHandle, hotkey_str: String) -> Result<(), String> {
    apply_hotkey_change(
        &app,
        "dialog",
        &hotkey_str,
        hotkey::current_dialog_hotkey,
        hotkey::change_dialog,
        hotkey::clear_dialog,
        hotkey::persist_dialog_hotkey,
    )
}

type ChangeHotkey = fn(
    &tauri::AppHandle,
    Option<tauri_plugin_global_shortcut::Modifiers>,
    tauri_plugin_global_shortcut::Code,
) -> Result<(), String>;
type ClearHotkey = fn(&tauri::AppHandle) -> Result<(), String>;

/// Registers the new hotkey (an empty value disables it) and persists it. The previous
/// registration is restored when persisting fails.
fn apply_hotkey_change(
    app: &tauri::AppHandle,
    kind: &str,
    hotkey_str: &str,
    current: fn() -> (String, bool),
    change: ChangeHotkey,
    clear: ClearHotkey,
    persist: fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    let _transaction = HOTKEY_COMMAND_LOCK
        .lock()
        .map_err(|error| format!("Hotkey command lock poisoned: {error}"))?;
    let normalized = hotkey_str.trim();
    let (previous, _) = current();
    register_hotkey(app, normalized, change, clear)?;
    if let Err(error) = persist(normalized) {
        let rollback = register_hotkey(app, &previous, change, clear);
        return Err(format_hotkey_persist_error(kind, error, rollback));
    }
    Ok(())
}

fn format_hotkey_persist_error(
    kind: &str,
    persist_error: String,
    rollback: Result<(), String>,
) -> String {
    match rollback {
        Ok(()) => format!(
            "Failed to persist {kind} hotkey; the runtime registration was restored: {persist_error}"
        ),
        Err(rollback_error) => format!(
            "Failed to persist {kind} hotkey ({persist_error}) and failed to restore runtime registration: {rollback_error}"
        ),
    }
}

fn register_hotkey(
    app: &tauri::AppHandle,
    hotkey_str: &str,
    change: ChangeHotkey,
    clear: ClearHotkey,
) -> Result<(), String> {
    if hotkey_str.trim().is_empty() {
        return clear(app);
    }
    let (modifiers, code) = hotkey::parse_hotkey(hotkey_str)?;
    change(app, modifiers, code)
}

#[tauri::command]
fn get_registered_hotkeys() -> RegisteredHotkeys {
    let (trigger_hotkey, trigger_persisted) = hotkey::current_trigger_hotkey();
    let (screenshot_hotkey, screenshot_persisted) = hotkey::current_screenshot_hotkey();
    let (dialog_hotkey, dialog_persisted) = hotkey::current_dialog_hotkey();
    RegisteredHotkeys {
        trigger_hotkey,
        trigger_persisted,
        screenshot_hotkey,
        screenshot_persisted,
        dialog_hotkey,
        dialog_persisted,
    }
}

fn show_settings_window<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Result<(), String> {
    let win = app
        .get_webview_window("settings")
        .ok_or_else(|| "settings window not found".to_string())?;
    if win.is_minimized().map_err(|e| e.to_string())? {
        win.unminimize().map_err(|e| e.to_string())?;
    }
    win.set_skip_taskbar(false).map_err(|e| e.to_string())?;
    win.show().map_err(|e| e.to_string())?;
    win.set_focus().map_err(|e| e.to_string())?;

    #[cfg(target_os = "windows")]
    {
        let app = app.clone();
        std::thread::spawn(move || {
            // Hidden windows can miss their first shell/taskbar activation pass on Windows.
            std::thread::sleep(std::time::Duration::from_millis(75));

            let app_for_lookup = app.clone();
            let _ = app.run_on_main_thread(move || {
                if let Some(win) = app_for_lookup.get_webview_window("settings") {
                    let _ = win.set_skip_taskbar(false);
                    if matches!(win.is_minimized(), Ok(true)) {
                        let _ = win.unminimize();
                    }
                    let _ = win.show();

                    if matches!(win.is_focused(), Ok(false)) {
                        let _ = win.set_focus();
                        if matches!(win.is_focused(), Ok(false)) {
                            let _ = win.request_user_attention(Some(
                                tauri::UserAttentionType::Informational,
                            ));
                        }
                    }
                }
            });
        });
    }

    Ok(())
}

// ── App setup ───────────────────────────────────────────────────────────

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Err(err) = acquire_single_instance_lock() {
        eprintln!("[setup] {err}");
        return;
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(hotkey::build_plugin())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event {
                record_native_drop_paths(window.label(), paths);
            }
        })
        .invoke_handler(tauri::generate_handler![
            lock_window,
            get_selection,
            inject_text,
            verify_focus,
            restore_focus,
            get_foreground_window_title,
            copy_to_clipboard,
            restore_clipboard,
            bind_focus_session,
            has_focus_session,
            screen_context::get_screen_context,
            screen_context::prime_screen_context,
            load_attachments_from_paths,
            pick_attachments,
            start_recording,
            cancel_recording,
            stop_recording,
            retry_transcription,
            discard_failed_recording,
            start_file_transcription,
            cancel_file_transcription,
            get_file_transcription,
            save_file_transcript,
            set_runtime_stt_config,
            set_api_key,
            has_api_key,
            set_stt_api_key,
            has_stt_api_key,
            get_stt_capabilities,
            list_local_stt_models,
            install_local_stt_model,
            cancel_local_stt_download,
            delete_local_stt_model,
            list_local_tts_models,
            install_local_tts_model,
            cancel_local_tts_download,
            delete_local_tts_model,
            select_local_tts_model,
            list_audio_devices,
            set_audio_device,
            set_launch_on_startup,
            get_launch_on_startup,
            call_llm,
            call_llm_text,
            call_llm_with_images,
            list_available_llm_models,
            clear_conversation,
            cancel_llm_request,
            preference_rate_result,
            preference_list_summaries,
            preference_get_summary,
            preference_clear_summary,
            preference_clear_all,
            route_transcript,
            change_hotkey,
            change_screenshot_hotkey,
            change_dialog_hotkey,
            get_registered_hotkeys,
            history_list,
            history_save,
            history_delete,
            history_clear,
            history_search,
            history_toggle_favorite,
            tts_speak,
            tts_stop,
            take_screenshot_region,
        ])
        .setup(|app| {
            #[cfg(desktop)]
            {
                let settings_item = MenuItem::with_id(
                    app,
                    "tray_open_settings",
                    "設定",
                    true,
                    Option::<&str>::None,
                )
                .map_err(|e| e.to_string())?;
                let quit_item =
                    MenuItem::with_id(app, "tray_quit", "離開", true, Option::<&str>::None)
                        .map_err(|e| e.to_string())?;
                let tray_menu = Menu::with_items(app, &[&settings_item, &quit_item])
                    .map_err(|e| e.to_string())?;

                let mut tray_builder = TrayIconBuilder::with_id("neuropen-tray")
                    .menu(&tray_menu)
                    .tooltip("NeuroPen")
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id().as_ref() {
                        "tray_open_settings" => {
                            let _ = show_settings_window(app);
                        }
                        "tray_quit" => app.exit(0),
                        _ => {}
                    });

                if let Some(icon) = app.default_window_icon().cloned() {
                    tray_builder = tray_builder.icon(icon);
                }

                tray_builder.build(app).map_err(|e| e.to_string())?;
            }

            if let Some(main_window) = app.get_webview_window("main") {
                let _ = main_window.hide();
            }

            // Initialize COM for UI Automation on the main thread
            selection::init_com();

            // Start selection watcher (background polling)
            selection::start_selection_watcher(app.handle().clone());

            let handle = app.handle().clone();
            if let Err(e) = hotkey::register_undo(&handle) {
                eprintln!("[setup] Failed to register undo hotkey: {e}");
            }
            if let Err(e) = hotkey::register_dialog(&handle) {
                eprintln!("[setup] Failed to register dialog hotkey: {e}");
            }
            if let Err(e) = hotkey::register_trigger(&handle) {
                eprintln!("[setup] Failed to register trigger hotkey: {e}");
            }
            if let Err(e) = hotkey::register_screenshot(&handle) {
                eprintln!("[setup] Failed to register screenshot hotkey: {e}");
            }

            // ── hotkey://press → start recording (press-and-hold) ──
            // Physical state of the trigger key. Key repeat must never reach
            // the session logic below: once a hands-free finish has stopped
            // capture, a repeat would otherwise lock a new focus session and
            // overwrite the clipboard cache the pending transcript depends on.
            let trigger_held = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let trigger_held_press = trigger_held.clone();
            let handle_press = app.handle().clone();
            app.listen("hotkey://press", move |_event| {
                println!("[event] hotkey://press received");

                if trigger_held_press.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    return;
                }

                // Forward another press without changing the captured target.
                // The frontend distinguishes key repeat from a hands-free stop.
                if stt::is_recording() {
                    let _ = handle_press.emit("neuropen://recording-press", ());
                    return;
                }

                // The pending transcript still needs its focus lock and
                // clipboard cache, so keep both until it has been delivered.
                if stt::is_transcribing() {
                    let _ = handle_press.emit("neuropen://transcription-busy", ());
                    return;
                }

                // Lock window & cache clipboard. If the clipboard contains a
                // non-restorable rich format, do not start a flow that could
                // later overwrite it.
                let focus_lock = window_focus::lock_foreground_window();
                if let Err(error) = clipboard::cache_clipboard_for_session(focus_lock.session_id) {
                    eprintln!("[event] Cannot start hotkey session: {error}");
                    let _ = handle_press.emit(
                        "neuropen://status",
                        serde_json::json!({ "message": error, "force": true }),
                    );
                    return;
                }

                // Check selection
                let sel = selection::get_selected_text();
                let (has_selection, selected_text) = match sel {
                    selection::SelectionResult::Selected(text) => (true, Some(text)),
                    _ => (false, None),
                };

                let initial_mode = mode_router::route_on_trigger(has_selection);
                // Compared natively: the webview takes keyboard focus from its own window,
                // so the frontend isFocused() reports false while a field is being edited.
                let in_own_settings = handle_press
                    .get_webview_window("settings")
                    .and_then(|window| window.hwnd().ok())
                    .is_some_and(|hwnd| hwnd.0 as isize == focus_lock.hwnd);

                let _ = handle_press.emit(
                    "neuropen://mode-start",
                    serde_json::json!({
                        "has_selection": has_selection,
                        "selected_text": selected_text,
                        "initial_mode": initial_mode,
                        "hwnd": focus_lock.hwnd,
                        "sessionId": focus_lock.session_id,
                        "inOwnSettings": in_own_settings,
                    }),
                );
            });

            // ── hotkey://release → stop recording ──
            let handle_release = app.handle().clone();
            app.listen("hotkey://release", move |_event| {
                println!("[event] hotkey://release received");
                trigger_held.store(false, std::sync::atomic::Ordering::SeqCst);
                let _ = handle_release.emit("neuropen://hotkey-release", ());
            });

            // Listen for hotkey://undo → undo last injection
            let handle_undo = app.handle().clone();
            app.listen("hotkey://undo", move |_event| {
                println!("[event] hotkey://undo received");
                let app = handle_undo.clone();
                // Undo waits for the hotkey keys to be released, so it must
                // not block the event thread.
                std::thread::spawn(move || {
                    let Some(result) = undo::undo_last_injection() else {
                        return;
                    };
                    let payload = match result {
                        Ok(true) => serde_json::json!({ "success": true }),
                        Ok(false) => {
                            serde_json::json!({ "success": false, "reason": "nothing_to_undo" })
                        }
                        Err(reason) => serde_json::json!({ "success": false, "reason": reason }),
                    };
                    let _ = app.emit("neuropen://undo-result", payload);
                });
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
