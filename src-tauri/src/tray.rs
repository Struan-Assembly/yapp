//! Menu bar / system tray icon and menu.

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Wry};

use crate::controller::Phase;

pub struct Tray {
    icon: TrayIcon,
    status: MenuItem<Wry>,
}

fn icon_bytes(phase: Phase) -> &'static [u8] {
    // macOS uses black template icons that the system recolors; Windows uses
    // coral icons that read on light and dark taskbars.
    #[cfg(target_os = "macos")]
    match phase {
        Phase::Starting | Phase::Recording => include_bytes!("../icons/tray/recording.png"),
        Phase::Transcribing => include_bytes!("../icons/tray/transcribing.png"),
        _ => include_bytes!("../icons/tray/idle.png"),
    }
    #[cfg(not(target_os = "macos"))]
    match phase {
        Phase::Starting | Phase::Recording => include_bytes!("../icons/tray/recording-color.png"),
        Phase::Transcribing => include_bytes!("../icons/tray/transcribing-color.png"),
        _ => include_bytes!("../icons/tray/idle-color.png"),
    }
}

fn status_text(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "Ready",
        Phase::Starting => "Starting…",
        Phase::Recording => "Listening…",
        Phase::Transcribing => "Transcribing…",
    }
}

pub fn create(app: &AppHandle) -> tauri::Result<Tray> {
    let status = MenuItem::with_id(app, "status", status_text(Phase::Idle), false, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Yapp", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status, &PredefinedMenuItem::separator(app)?, &settings, &quit])?;

    let icon = TrayIconBuilder::with_id("yapp")
        .icon(Image::from_bytes(icon_bytes(Phase::Idle))?)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("Yapp")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "settings" => crate::show_settings(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(Tray { icon, status })
}

impl Tray {
    pub fn set_phase(&self, phase: Phase) {
        if let Ok(img) = Image::from_bytes(icon_bytes(phase)) {
            let _ = self.icon.set_icon(Some(img));
            #[cfg(target_os = "macos")]
            let _ = self.icon.set_icon_as_template(true);
        }
        let _ = self.status.set_text(status_text(phase));
    }
}
