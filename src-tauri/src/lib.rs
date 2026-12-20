mod apps;
mod clipboard;
mod controller;
mod file_job;
mod history;
mod hotkey;
mod lab;
mod logging;
mod models;
mod overlay;
mod tidy_model;
mod paste;
mod permissions;
mod problem;
mod projects;
mod recorder;
mod settings;
mod sound;
mod system_events;
mod tray;

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, RunEvent, WindowEvent};
use tauri_plugin_autostart::ManagerExt;

use controller::{Controller, ModelStatus};
use file_job::{FileJob, FileJobs};
use settings::Settings;

type Ctl<'a> = tauri::State<'a, Arc<Controller>>;
type Files<'a> = tauri::State<'a, Arc<FileJobs>>;

#[tauri::command]
fn get_settings(ctl: Ctl) -> Settings {
    ctl.settings()
}

#[tauri::command]
fn save_settings(app: AppHandle, ctl: Ctl, settings: Settings) -> Result<(), String> {
    let autostart = app.autolaunch();
    let enabled = autostart.is_enabled().unwrap_or(false);
    if settings.start_at_login != enabled {
        let r = if settings.start_at_login { autostart.enable() } else { autostart.disable() };
        r.map_err(|e| format!("Couldn't change start at login: {e}"))?;
    }
    ctl.update_settings(settings).map_err(|e| format!("{e:#}"))
}

/// The overlay page answers each state it is sent, and asks for the current
/// one when it loads.
#[tauri::command]
fn overlay_seen(ctl: Ctl) -> controller::StatePayload {
    ctl.overlay_seen()
}

#[tauri::command]
fn list_microphones() -> Vec<String> {
    recorder::list_devices()
}

#[tauri::command]
fn model_status(ctl: Ctl) -> ModelStatus {
    ctl.model_status()
}

#[tauri::command]
fn download_model(ctl: Ctl) {
    ctl.inner().start_download();
}

#[tauri::command]
fn cancel_download(ctl: Ctl) {
    ctl.cancel_download();
}

/// Whether the global shortcut can be heard: working, reinstalling, or
/// failed with a reason.
#[tauri::command]
fn hotkey_health(ctl: Ctl) -> hotkey::Health {
    ctl.hotkey_health()
}

/// Whether Yapp can record: working, no microphone, or failed with a reason.
#[tauri::command]
fn mic_health(ctl: Ctl) -> recorder::MicHealth {
    ctl.mic_health()
}

/// What is stopping dictation right now, if anything.
#[tauri::command]
fn current_problem(ctl: Ctl) -> Option<problem::Problem> {
    ctl.problem()
}

/// Apps Yapp has typed into, with their writing style.
#[tauri::command]
fn list_apps(ctl: Ctl) -> Vec<controller::AppRow> {
    ctl.apps()
}

/// Opens the microphone for the level meter in Settings, or stops.
#[tauri::command]
fn mic_monitor(ctl: Ctl, on: bool) {
    ctl.mic_monitor(on);
}

#[tauri::command]
fn mic_level(ctl: Ctl) -> f32 {
    ctl.mic_level()
}

#[tauri::command]
fn lab_list(app: AppHandle) -> Vec<lab::Clip> {
    lab::list(&controller::data_dir(&app))
}

#[tauri::command]
fn lab_set_expected(app: AppHandle, id: String, expected: Option<String>) -> Result<lab::Clip, String> {
    lab::set_expected(&controller::data_dir(&app), &id, expected).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn lab_delete(app: AppHandle, id: String) -> Result<(), String> {
    lab::delete(&controller::data_dir(&app), &id).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn lab_delete_all(app: AppHandle) -> Result<(), String> {
    lab::delete_all(&controller::data_dir(&app)).map_err(|e| format!("{e:#}"))
}

/// A clip's recording as WAV bytes, for playing it on the page.
#[tauri::command]
fn lab_audio(app: AppHandle, id: String) -> Result<tauri::ipc::Response, String> {
    let dir = lab::dir(&controller::data_dir(&app), &id).map_err(|e| format!("{e:#}"))?;
    let bytes = std::fs::read(dir.join(yapp_core::lab::RECORDING)).map_err(|e| e.to_string())?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
fn lab_open_folder(app: AppHandle) -> Result<(), String> {
    lab::open_folder(&controller::data_dir(&app)).map_err(|e| format!("{e:#}"))
}

/// Runs every marked clip again with the current settings. Off the main
/// thread: it transcribes each clip.
#[tauri::command]
async fn lab_run(ctl: tauri::State<'_, Arc<Controller>>) -> Result<Vec<lab::Rerun>, String> {
    let ctl = ctl.inner().clone();
    tauri::async_runtime::spawn_blocking(move || ctl.lab_rerun())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn get_history(ctl: Ctl) -> Vec<history::Entry> {
    ctl.history()
}

#[tauri::command]
fn copy_history_item(ctl: Ctl, at: u64) -> Result<(), String> {
    ctl.copy_history_item(at).map_err(|e| format!("{e:#}"))
}

/// Replaces an entry's text with the user's correction and returns the
/// vocabulary rules it suggests. Nothing is saved.
#[tauri::command]
fn correct_history_item(ctl: Ctl, at: u64, text: String) -> Result<Vec<settings::VocabRule>, String> {
    ctl.correct_history_item(at, &text).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn delete_history_item(ctl: Ctl, at: u64) {
    ctl.delete_history_item(at);
}

#[tauri::command]
fn clear_history(ctl: Ctl) {
    ctl.clear_history();
}

#[tauri::command]
fn file_job(files: Files) -> FileJob {
    files.current()
}

/// Starts transcribing a file dropped on the Transcribe page. Only the path
/// crosses IPC; the file is read here.
#[tauri::command]
fn transcribe_file(ctl: Ctl, files: Files, path: std::path::PathBuf) -> Result<(), String> {
    files.start(ctl.inner().clone(), path)
}

/// Opens a file dialog and starts transcribing the file picked. Async so the
/// dialog does not block the main thread.
#[tauri::command]
async fn choose_file(ctl: Ctl<'_>, files: Files<'_>) -> Result<(), String> {
    let (ctl, files) = (ctl.inner().clone(), files.inner().clone());
    tauri::async_runtime::spawn_blocking(move || files.choose(ctl)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_file(files: Files) {
    files.cancel();
}

#[tauri::command]
fn clear_file(files: Files) {
    files.clear();
}

#[tauri::command]
fn copy_file_transcript(files: Files) -> Result<(), String> {
    files.copy()
}

/// Asks where to save the transcript as Markdown and writes it. Returns the
/// saved file's name, or null when the dialog was cancelled.
#[tauri::command]
async fn save_file_transcript(files: Files<'_>) -> Result<Option<String>, String> {
    let files = files.inner().clone();
    tauri::async_runtime::spawn_blocking(move || files.save()).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn project_status(ctl: Ctl) -> Vec<projects::Summary> {
    ctl.project_status()
}

/// Opens the folder picker and returns the folder chosen, or null when it
/// was cancelled. Async so the dialog does not block the main thread.
#[tauri::command]
async fn choose_project_folder(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .blocking_pick_folder()
            .map(|p| p.into_path().map(|p| p.to_string_lossy().into_owned()).map_err(|e| e.to_string()))
            .transpose()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Permissions {
    accessibility: bool,
    needs_accessibility: bool,
}

#[tauri::command]
fn permissions() -> Permissions {
    Permissions {
        accessibility: permissions::accessibility_granted(),
        needs_accessibility: cfg!(target_os = "macos"),
    }
}

#[tauri::command]
fn request_accessibility() {
    permissions::request_accessibility();
}

/// Pauses the global shortcut while the settings window records a new one.
#[tauri::command]
fn set_shortcut_capture(ctl: Ctl, active: bool) {
    if let Some(h) = ctl.hotkey.get() {
        h.set_paused(active);
    }
}

#[tauri::command]
fn platform() -> &'static str {
    std::env::consts::OS
}

/// The system material behind the settings page: "vibrancy" on macOS, "mica" on
/// Windows 11, "none" on Windows 10, where the page paints a solid background.
#[tauri::command]
fn window_material() -> &'static str {
    #[cfg(target_os = "macos")]
    return "vibrancy";
    #[cfg(windows)]
    return if windows_build() >= 22000 { "mica" } else { "none" };
    #[cfg(not(any(target_os = "macos", windows)))]
    return "none";
}

/// The Windows build number. RtlGetVersion reports the real version whatever
/// the app manifest says.
#[cfg(windows)]
fn windows_build() -> u32 {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    if unsafe { RtlGetVersion(&mut info) }.is_ok() { info.dwBuildNumber } else { 0 }
}

/// Paints the Settings title bar and border in Yapp's colours instead of the
/// accent colour that "Show accent colour on title bars and window borders"
/// puts there. The caption matches the Mica page below it and the border is a
/// quiet grey. Windows 10 has no such attributes and keeps its own colours.
#[cfg(windows)]
fn paint_title_bar(hwnd: tauri::Result<windows::Win32::Foundation::HWND>, theme: tauri::Theme) {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
    };
    if windows_build() < 22000 {
        return;
    }
    let Ok(hwnd) = hwnd else { return };
    // COLORREF is 0x00BBGGRR. The caption colours are Mica's base colours.
    let (caption, text, border): (u32, u32, u32) = match theme {
        tauri::Theme::Dark => (0x202020, 0xffffff, 0x3c3c3c),
        _ => (0xf3f3f3, 0x1a1a1a, 0xd0d0d0),
    };
    for (attribute, color) in [(DWMWA_CAPTION_COLOR, caption), (DWMWA_TEXT_COLOR, text), (DWMWA_BORDER_COLOR, border)] {
        let _ = unsafe {
            DwmSetWindowAttribute(hwnd, attribute, &color as *const u32 as _, std::mem::size_of::<u32>() as u32)
        };
    }
}

pub fn show_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_settings(app)))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--background"]),
        ))
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            if let Ok(dir) = app.path().app_log_dir() {
                logging::init(&dir);
            }
            system_events::start();
            let ctl = Controller::new(handle.clone());
            app.manage(ctl.clone());
            let files = FileJobs::new(handle.clone());
            app.manage(files.clone());
            ctl.start();

            // Settings calls commands that need the controller as soon as its
            // page loads, so its window is built only once the controller is
            // managed. Built by Tauri at startup, it could load first and fail.
            if let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == "main") {
                let _main = tauri::WebviewWindowBuilder::from_config(&handle, cfg)?.build()?;
                #[cfg(windows)]
                if let Ok(theme) = _main.theme() {
                    paint_title_bar(_main.hwnd(), theme);
                }
            }

            let _ = ctl.tray.set(tray::create(&handle)?);
            ctl.sync_tray();
            // Debug builds can start with sample dictations, for pictures of
            // the history without speaking. Release builds ignore the flag.
            #[cfg(debug_assertions)]
            if std::env::args().any(|a| a == "--seed-history") {
                ctl.seed_history();
            }
            // Debug builds can start with sample apps on the Styles page, for
            // pictures without dictating into them.
            // Debug builds can show the overlay mid-dictation with sample
            // words, or while the microphone wakes, for pictures without a
            // microphone.
            #[cfg(debug_assertions)]
            if std::env::args().any(|a| a == "--preview-overlay") {
                ctl.seed_preview_overlay(controller::Phase::Recording);
            }
            #[cfg(debug_assertions)]
            if std::env::args().any(|a| a == "--preview-starting") {
                ctl.seed_preview_overlay(controller::Phase::Starting);
            }
            // Debug builds can be forced into the light or dark look, for
            // pictures of both without changing the system setting.
            #[cfg(debug_assertions)]
            if let Some(theme) = std::env::args().find_map(|a| a.strip_prefix("--theme=").map(str::to_string)) {
                handle.set_theme(match theme.as_str() {
                    "dark" => Some(tauri::Theme::Dark),
                    "light" => Some(tauri::Theme::Light),
                    _ => None,
                });
            }
            #[cfg(debug_assertions)]
            if std::env::args().any(|a| a == "--seed-apps") {
                ctl.seed_apps();
            }
            #[cfg(debug_assertions)]
            if std::env::args().any(|a| a == "--seed-projects") {
                ctl.seed_projects();
            }
            // Debug builds can be told to show a problem, for pictures:
            // --force-problem=shortcut|mic|model|accessibility.
            #[cfg(debug_assertions)]
            if let Some(kind) = std::env::args().find_map(|a| a.strip_prefix("--force-problem=").map(str::to_string)) {
                ctl.force_problem(&kind);
            }
            // Debug builds can transcribe a file at launch, once the model is
            // installed, for pictures of a job without a file dialog or drop.
            #[cfg(debug_assertions)]
            if let Some(path) = std::env::args().find_map(|a| a.strip_prefix("--transcribe-file=").map(str::to_string)) {
                let (ctl, files) = (ctl.clone(), files.clone());
                std::thread::spawn(move || {
                    while !ctl.model_status().installed {
                        std::thread::sleep(std::time::Duration::from_millis(500));
                    }
                    if let Err(e) = files.start(ctl, path.into()) {
                        log::warn!("--transcribe-file: {e}");
                    }
                });
            }
            let hk = {
                let (ctl, health) = (ctl.clone(), ctl.clone());
                hotkey::Hotkey::start(
                    Arc::new(move |e| ctl.on_hotkey(e)),
                    Arc::new(move |h| health.on_hotkey_health(h)),
                )
            };
            hk.set_shortcut(ctl.settings().shortcut);
            let _ = ctl.hotkey.set(hk);

            overlay::place(&handle);
            ctl.ensure_engine_async();
            ctl.check_tidy_update();
            ctl.scan_projects();

            // Open settings on first run or when setup is incomplete.
            let launched_at_login = std::env::args().any(|a| a == "--background");
            let ready = ctl.model_status().installed && permissions::accessibility_granted();
            if !ready || !launched_at_login {
                show_settings(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            #[cfg(windows)]
            if let WindowEvent::ThemeChanged(theme) = event {
                if window.label() == "main" {
                    paint_title_bar(window.hwnd(), *theme);
                }
            }
            // Closing settings hides it; Yapp keeps running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            list_microphones,
            overlay_seen,
            model_status,
            download_model,
            cancel_download,
            permissions,
            request_accessibility,
            set_shortcut_capture,
            platform,
            window_material,
            hotkey_health,
            mic_health,
            current_problem,
            list_apps,
            mic_monitor,
            mic_level,
            project_status,
            choose_project_folder,
            lab_list,
            lab_set_expected,
            lab_delete,
            lab_delete_all,
            lab_audio,
            lab_open_folder,
            lab_run,
            get_history,
            copy_history_item,
            correct_history_item,
            delete_history_item,
            clear_history,
            file_job,
            transcribe_file,
            choose_file,
            cancel_file,
            clear_file,
            copy_file_transcript,
            save_file_transcript,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Yapp");

    app.run(|_app, event| {
        if let RunEvent::ExitRequested { api, code, .. } = event {
            // Keep running in the tray when the last window closes.
            if code.is_none() {
                api.prevent_exit();
            }
        }
    });
}
