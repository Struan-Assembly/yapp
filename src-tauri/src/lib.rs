mod clipboard;
mod controller;
mod history;
mod hotkey;
mod models;
mod paste;
mod permissions;
mod recorder;
mod settings;
mod sound;
mod tray;

use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Manager, PhysicalPosition, RunEvent, WindowEvent};
use tauri_plugin_autostart::ManagerExt;

use controller::{Controller, ModelStatus};
use settings::Settings;

type Ctl<'a> = tauri::State<'a, Arc<Controller>>;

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

#[tauri::command]
fn get_history(ctl: Ctl) -> Vec<history::Entry> {
    ctl.history()
}

#[tauri::command]
fn copy_history_item(ctl: Ctl, index: usize) -> Result<(), String> {
    ctl.copy_history_item(index).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn clear_history(ctl: Ctl) {
    ctl.clear_history();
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

pub fn show_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Puts the overlay at the bottom center of the primary screen.
fn place_overlay(app: &AppHandle) {
    let Some(overlay) = app.get_webview_window("overlay") else { return };
    let monitor = overlay.primary_monitor().ok().flatten();
    if let (Some(m), Ok(size)) = (monitor, overlay.outer_size()) {
        let area = m.work_area();
        let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
        let y = area.position.y + area.size.height as i32 - size.height as i32 - (24.0 * m.scale_factor()) as i32;
        let _ = overlay.set_position(PhysicalPosition::new(x, y));
    }
    let _ = overlay.set_ignore_cursor_events(true);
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
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let handle = app.handle().clone();
            let ctl = Controller::new(handle.clone());
            app.manage(ctl.clone());
            ctl.start();

            // Settings calls commands that need the controller as soon as its
            // page loads, so its window is built only once the controller is
            // managed. Built by Tauri at startup, it could load first and fail.
            if let Some(cfg) = app.config().app.windows.iter().find(|w| w.label == "main") {
                tauri::WebviewWindowBuilder::from_config(&handle, cfg)?.build()?;
            }

            let _ = ctl.tray.set(tray::create(&handle)?);
            // Debug builds can start with sample dictations, for pictures of
            // the history without speaking. Release builds ignore the flag.
            #[cfg(debug_assertions)]
            if std::env::args().any(|a| a == "--seed-history") {
                ctl.seed_history();
            }
            let hk = {
                let ctl = ctl.clone();
                hotkey::Hotkey::start(Arc::new(move |e| ctl.on_hotkey(e)))
            };
            hk.set_shortcut(ctl.settings().shortcut);
            let _ = ctl.hotkey.set(hk);

            place_overlay(&handle);
            ctl.ensure_engine_async();

            // Open settings on first run or when setup is incomplete.
            let launched_at_login = std::env::args().any(|a| a == "--background");
            let ready = ctl.model_status().installed && permissions::accessibility_granted();
            if !ready || !launched_at_login {
                show_settings(&handle);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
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
            model_status,
            download_model,
            cancel_download,
            permissions,
            request_accessibility,
            set_shortcut_capture,
            platform,
            window_material,
            get_history,
            copy_history_item,
            clear_history,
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
