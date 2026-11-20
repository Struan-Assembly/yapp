//! Menu bar / system tray icon and menu.

use std::sync::{Arc, Mutex};

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{TrayIcon, TrayIconBuilder};
use tauri::{AppHandle, Manager, Wry};

use crate::controller::{Controller, Phase};
use crate::history::{self, Entry};

/// How many dictations the Recent submenu lists.
const RECENT: usize = 5;

pub struct Tray {
    app: AppHandle,
    icon: TrayIcon,
    status: MenuItem<Wry>,
    recent: Submenu<Wry>,
    /// What is stopping dictation, and the phase the tray is showing.
    shown: Mutex<(Option<String>, Phase)>,
}

fn icon_bytes(phase: Phase, problem: bool) -> &'static [u8] {
    // macOS uses black template icons that the system recolors; Windows uses
    // coral icons that read on light and dark taskbars.
    #[cfg(target_os = "macos")]
    match phase {
        Phase::Idle if problem => include_bytes!("../icons/tray/attention.png"),
        Phase::Starting | Phase::Recording => include_bytes!("../icons/tray/recording.png"),
        Phase::Transcribing => include_bytes!("../icons/tray/transcribing.png"),
        _ => include_bytes!("../icons/tray/idle.png"),
    }
    #[cfg(not(target_os = "macos"))]
    match phase {
        Phase::Idle if problem => include_bytes!("../icons/tray/attention-color.png"),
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
    let recent = Submenu::with_id(app, "recent", "Recent", false)?;
    recent.append(&empty_item(app)?)?;
    let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Yapp", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[&status, &PredefinedMenuItem::separator(app)?, &recent, &settings, &quit],
    )?;

    let icon = TrayIconBuilder::with_id("yapp")
        .icon(Image::from_bytes(icon_bytes(Phase::Idle, false))?)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("Yapp")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "settings" => crate::show_settings(app),
            "quit" => app.exit(0),
            id => {
                if let Some(at) = id.strip_prefix("recent-").and_then(|at| at.parse().ok()) {
                    if let Err(e) = app.state::<Arc<Controller>>().copy_history_item(at) {
                        log::warn!("{e:#}");
                    }
                }
            }
        })
        .build(app)?;
    Ok(Tray { app: app.clone(), icon, status, recent, shown: Mutex::new((None, Phase::Idle)) })
}

fn empty_item(app: &AppHandle) -> tauri::Result<MenuItem<Wry>> {
    MenuItem::with_id(app, "recent-empty", "No dictations yet", false, None::<&str>)
}

/// Windows menus read `&` as a mnemonic marker, so it is doubled to show.
fn menu_text(text: &str) -> String {
    if cfg!(windows) {
        text.replace('&', "&&")
    } else {
        text.to_string()
    }
}

impl Tray {
    pub fn set_phase(&self, phase: Phase) {
        let mut shown = self.shown.lock().unwrap();
        shown.1 = phase;
        self.apply(&shown);
    }

    /// Shows what is stopping dictation, or clears it. While a dictation is
    /// under way the phase wins, and the problem returns when it ends.
    pub fn set_problem(&self, problem: Option<&str>) {
        let mut shown = self.shown.lock().unwrap();
        shown.0 = problem.map(str::to_string);
        self.apply(&shown);
    }

    fn apply(&self, (problem, phase): &(Option<String>, Phase)) {
        let problem = problem.as_deref().filter(|_| *phase == Phase::Idle);
        if let Ok(img) = Image::from_bytes(icon_bytes(*phase, problem.is_some())) {
            let _ = self.icon.set_icon(Some(img));
            #[cfg(target_os = "macos")]
            let _ = self.icon.set_icon_as_template(true);
        }
        let _ = self.status.set_text(problem.unwrap_or(status_text(*phase)));
        let _ = self.icon.set_tooltip(Some(match problem {
            Some(p) => format!("Yapp: {p}"),
            None => "Yapp".to_string(),
        }));
    }

    /// Lists the newest dictations; clicking one copies its full text.
    pub fn set_history(&self, entries: &[Entry]) {
        if let Err(e) = self.fill_recent(entries) {
            log::warn!("Couldn't update the Recent menu: {e}");
        }
    }

    fn fill_recent(&self, entries: &[Entry]) -> tauri::Result<()> {
        for item in self.recent.items()? {
            self.recent.remove(&item)?;
        }
        if entries.is_empty() {
            self.recent.append(&empty_item(&self.app)?)?;
        }
        for entry in entries.iter().take(RECENT) {
            let text = menu_text(&history::label(&entry.text));
            self.recent.append(&MenuItem::with_id(&self.app, format!("recent-{}", entry.at), text, true, None::<&str>)?)?;
        }
        self.recent.set_enabled(!entries.is_empty())
    }
}
