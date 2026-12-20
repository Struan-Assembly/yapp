//! The dictation loop: hotkey -> record -> trim -> transcribe -> paste.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_clipboard_manager::ClipboardExt;
use yapp_core::cleanup::KeyAction;
use yapp_core::live::{self, Live};
use yapp_core::pipeline::{self, ms, Timings, Trace};
use yapp_core::tidy::Tidy;
use yapp_core::Engine;

use crate::history::{Entry, History};
use crate::hotkey::{Health, Hotkey, HotkeyEvent};
use crate::problem::{self, Problem};
use crate::recorder::{MicHealth, Recorder, Recording};
use crate::settings::{self, Mode, Output, Settings, VocabRule};
use crate::system_events::{self, SystemEvent};
use crate::tray::Tray;
use crate::{apps, lab, models, overlay, paste, permissions, projects, sound, tidy_model};

/// Presses shorter than this in hold mode are treated as accidental.
const MIN_HOLD: Duration = Duration::from_millis(250);
/// Audio still captured after the key is released, since people often let go
/// while saying the last syllable. On fixture WAVs, cutting 250 ms off the end
/// of speech lost the last word.
const TAIL: Duration = Duration::from_millis(250);
/// When the microphone has heard nothing at speech level for this long at
/// release, the user already finished and the tail is skipped.
const QUIET_AT_RELEASE: Duration = Duration::from_millis(200);

/// A recording left running stops on its own after this long. Chosen, not
/// measured: long enough for any dictation, short enough that a forgotten
/// toggle recording does not hold the microphone and memory for hours.
const MAX_RECORDING: Duration = Duration::from_secs(30 * 60);
/// What the overlay says when a recording hit [`MAX_RECORDING`].
const LIMIT_COPIED: &str = "Stopped after 30 minutes. The text was copied.";
const LIMIT_NO_SPEECH: &str = "Stopped after 30 minutes. No speech was heard.";

/// Why a recording stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    /// The shortcut, or a lost microphone.
    User,
    /// It ran for [`MAX_RECORDING`].
    Limit,
}

/// Whether a recording that has run this long must stop on its own.
fn over_limit(recording_for: Duration) -> bool {
    recording_for >= MAX_RECORDING
}

/// How a finished dictation is delivered. A recording that stopped on its own
/// is copied, never pasted: the app in front may no longer be the one the user
/// meant. Without Accessibility Yapp can only copy.
fn delivery(chosen: Output, stop: Stop, can_paste: bool) -> Output {
    if stop == Stop::Limit || !can_paste {
        Output::Copy
    } else {
        chosen
    }
}

/// The key to press once a dictation is delivered: the one it asked for, else
/// Enter when it pasted text into an app with auto-send. Only a paste presses
/// keys, and a snippet never does.
fn key_after(output: Output, snippet: bool, asked: Option<KeyAction>, has_text: bool, auto_send: bool) -> Option<KeyAction> {
    if output != Output::Paste || snippet {
        return None;
    }
    asked.or((has_text && auto_send).then_some(KeyAction::Enter))
}

/// How often a recording is checked for a finished stretch of speech.
const CHUNK_POLL: Duration = Duration::from_secs(1);

/// Whether a recording shows its words as they are heard. With either switch
/// off nothing is decoded for the preview and nothing dictated is shown.
fn previewing(show_overlay: bool, live_preview: bool) -> bool {
    show_overlay && live_preview
}

/// The wait after a preview decode that took `took` before the next one: at
/// least a second, and twice the decode, so a slow computer spends at most a
/// third of its time on previews and release rarely waits for the engine.
fn preview_gap(took: Duration) -> Duration {
    (took * 2).max(Duration::from_secs(1))
}

/// Whether entering `phase` clears the preview. Transcribing keeps it, so the
/// card does not shrink just before the text is pasted.
fn clears_preview(phase: Phase) -> bool {
    matches!(phase, Phase::Starting | Phase::Idle)
}

/// The words heard so far, for the overlay only. Never logged or saved.
#[derive(Clone, Default, Serialize)]
pub struct PreviewPayload {
    pub settled: String,
    pub tail: String,
}

/// The thread transcribing a recording's finished speech while it records.
struct Background {
    /// Dropping it stops the thread at once, even mid-wait.
    stop: Sender<()>,
    thread: std::thread::JoinHandle<Option<Live>>,
}

/// Work for the controller thread.
enum Event {
    Hotkey(HotkeyEvent),
    /// The microphone disconnected during a recording.
    MicLost,
    /// The recording reached [`MAX_RECORDING`].
    Limit,
    System(SystemEvent),
    HotkeyHealth(Health),
    MicHealth(MicHealth),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Idle,
    /// Shortcut pressed, microphone opening.
    Starting,
    Recording,
    Transcribing,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatePayload {
    pub phase: Phase,
    pub error: Option<String>,
    /// A message for the overlay when nothing failed.
    pub notice: Option<String>,
    pub show_overlay: bool,
    /// What is stopping dictation right now, when something is.
    pub problem: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelStatus {
    pub installed: bool,
    /// The tidy model, which a speech model installed before it may lack.
    pub tidy_installed: bool,
    /// A newer tidy model is published than the one installed.
    pub tidy_update: bool,
    /// Bytes of the tidy model alone, for its own download.
    pub tidy_size: u64,
    pub loaded: bool,
    pub downloading: bool,
    pub downloaded: u64,
    pub total: u64,
    pub error: Option<String>,
}

/// What a saved test lab clip is made from.
struct ClipParts<'a> {
    recording: &'a Recording,
    trace: &'a Trace,
    t: &'a Timings,
    app: Option<&'a apps::App>,
    style: Option<yapp_core::style::Style>,
}

/// An app in the Styles list.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRow {
    pub id: String,
    pub name: String,
    pub style: yapp_core::style::Style,
    pub built_in: yapp_core::style::Style,
}

/// The engine lock, held while the engine is known to be loaded.
pub(crate) struct LoadedEngine<'a>(MutexGuard<'a, Option<Engine>>);

impl std::ops::Deref for LoadedEngine<'_> {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        self.0.as_ref().expect("engine loaded")
    }
}

impl std::ops::DerefMut for LoadedEngine<'_> {
    fn deref_mut(&mut self) -> &mut Engine {
        self.0.as_mut().expect("engine loaded")
    }
}

pub struct Controller {
    app: AppHandle,
    settings: Mutex<Settings>,
    phase: Mutex<Phase>,
    started: Mutex<Option<Instant>>,
    recorder: Recorder,
    engine: Mutex<Option<Engine>>,
    /// The tidy model once loaded. Its own lock, so tidying never waits on
    /// the speech engine.
    tidy: Mutex<Option<Arc<Mutex<Tidy>>>>,
    /// The published tidy model's manifest, once read.
    tidy_remote: Mutex<Option<tidy_model::Manifest>>,
    /// Counts tidy downloads started, so a slow startup check never writes
    /// over what a download found.
    tidy_downloads: std::sync::atomic::AtomicUsize,
    background: Mutex<Option<Background>>,
    /// Names in the latest copy, read at key press after the microphone opens.
    copied: Mutex<crate::clipboard::Copied>,
    /// Index of the linked project folders, scanned in the background.
    projects: Arc<projects::Manager>,
    model: Mutex<ModelStatus>,
    cancel_download: Mutex<Option<Arc<AtomicBool>>>,
    history: Mutex<History>,
    hotkey_health: Mutex<(Health, Instant)>,
    mic_seen: Mutex<(MicHealth, Instant)>,
    problem: Mutex<Option<Problem>>,
    #[cfg(debug_assertions)]
    forced_problem: Mutex<Option<Problem>>,
    pub hotkey: OnceLock<Hotkey>,
    pub tray: OnceLock<Tray>,
    events: OnceLock<Sender<Event>>,
    /// Whether the overlay page still answers.
    overlay: Mutex<overlay::Watch>,
}

impl Controller {
    pub fn new(app: AppHandle) -> Arc<Self> {
        let settings = settings::load(&config_dir(&app));
        let installed = models::is_installed(&data_dir(&app));
        tidy_model::migrate(&data_dir(&app));
        tidy_model::finish_pending(&data_dir(&app));
        let tidy_installed = tidy_model::installed(&data_dir(&app));
        Arc::new(Self {
            app,
            settings: Mutex::new(settings),
            phase: Mutex::new(Phase::Idle),
            started: Mutex::new(None),
            recorder: Recorder::new(),
            engine: Mutex::new(None),
            tidy: Mutex::new(None),
            tidy_remote: Mutex::new(None),
            tidy_downloads: std::sync::atomic::AtomicUsize::new(0),
            background: Mutex::new(None),
            copied: Mutex::new(Default::default()),
            projects: Arc::new(projects::Manager::default()),
            model: Mutex::new(ModelStatus {
                installed,
                tidy_installed,
                tidy_update: false,
                tidy_size: tidy_model::SIZE_HINT,
                loaded: false,
                downloading: false,
                downloaded: 0,
                total: models::speech_size() + tidy_model::SIZE_HINT,
                error: None,
            }),
            cancel_download: Mutex::new(None),
            history: Mutex::new(History::default()),
            hotkey_health: Mutex::new((Health::Reinstalling, Instant::now())),
            mic_seen: Mutex::new((MicHealth::Working, Instant::now())),
            problem: Mutex::new(None),
            #[cfg(debug_assertions)]
            forced_problem: Mutex::new(None),
            hotkey: OnceLock::new(),
            tray: OnceLock::new(),
            events: OnceLock::new(),
            overlay: Mutex::new(overlay::Watch::default()),
        })
    }

    /// Starts the worker that handles hotkey events. Opening the microphone
    /// can block, so it must not run on the keyboard hook thread.
    pub fn start(self: &Arc<Self>) {
        let (tx, rx) = channel::<Event>();
        let _ = self.events.set(tx);
        let this = self.clone();
        std::thread::Builder::new()
            .name("yapp-controller".into())
            .spawn(move || {
                for event in rx {
                    this.handle(event);
                }
            })
            .expect("spawn controller thread");
        let tx = self.events.get().cloned();
        if let Some(tx) = tx {
            let tx = Mutex::new(tx);
            system_events::subscribe(move |e| {
                let _ = tx.lock().unwrap().send(Event::System(e));
            });
        }
        if let Some(tx) = self.events.get().cloned() {
            let tx = Mutex::new(tx);
            self.recorder.on_health(Arc::new(move |h| {
                let _ = tx.lock().unwrap().send(Event::MicHealth(h));
            }));
        }
        self.apply_mic_mode();
        let this = self.clone();
        std::thread::Builder::new()
            .name("yapp-problem".into())
            .spawn(move || loop {
                this.refresh_problem();
                std::thread::sleep(Duration::from_millis(500));
            })
            .expect("spawn problem thread");
    }

    /// What is stopping dictation right now, from the live health of the
    /// shortcut, the microphone, Accessibility and the model.
    fn find_problem(&self) -> Option<Problem> {
        #[cfg(debug_assertions)]
        if let Some(p) = self.forced_problem.lock().unwrap().clone() {
            return Some(p);
        }
        let (hotkey, hotkey_for) = {
            let h = self.hotkey_health.lock().unwrap();
            (h.0.clone(), h.1.elapsed())
        };
        let mic = self.recorder.health();
        let mic_for = {
            let mut seen = self.mic_seen.lock().unwrap();
            if seen.0 != mic {
                *seen = (mic.clone(), Instant::now());
            }
            seen.1.elapsed()
        };
        problem::find(&problem::Inputs {
            model_installed: self.model.lock().unwrap().installed,
            accessibility_granted: permissions::accessibility_granted(),
            hotkey: &hotkey,
            hotkey_for,
            mic: &mic,
            mic_for,
        })
    }

    /// Tells the tray and Settings when the problem appears, changes or clears.
    fn refresh_problem(&self) {
        let now = self.find_problem();
        {
            let mut last = self.problem.lock().unwrap();
            if *last == now {
                return;
            }
            *last = now.clone();
        }
        match &now {
            Some(p) => log::warn!("problem: {}", p.text),
            None => log::info!("problem cleared"),
        }
        if let Some(t) = self.tray.get() {
            t.set_problem(now.as_ref().map(|p| p.text.as_str()));
        }
        let _ = self.app.emit("yapp://problem", now);
    }

    /// Brings a tray created after the first problem up to date.
    pub fn sync_tray(&self) {
        let p = self.problem();
        if let Some(t) = self.tray.get() {
            t.set_problem(p.as_ref().map(|p| p.text.as_str()));
        }
    }

    /// The problem on show, for Settings.
    pub fn problem(&self) -> Option<Problem> {
        self.problem.lock().unwrap().clone()
    }

    /// Debug builds can be told to show a problem, for pictures.
    #[cfg(debug_assertions)]
    pub fn force_problem(&self, kind: &str) {
        *self.forced_problem.lock().unwrap() = problem::forced(kind);
        self.refresh_problem();
    }

    /// Called from the hotkey thread; returns immediately.
    pub fn on_hotkey(&self, event: HotkeyEvent) {
        if let Some(tx) = self.events.get() {
            let _ = tx.send(Event::Hotkey(event));
        }
    }

    /// Called from the hotkey listener when its health changes; returns
    /// immediately.
    pub fn on_hotkey_health(&self, health: Health) {
        if let Some(tx) = self.events.get() {
            let _ = tx.send(Event::HotkeyHealth(health));
        }
    }

    /// Whether the shortcut can be heard right now.
    pub fn hotkey_health(&self) -> Health {
        self.hotkey_health.lock().unwrap().0.clone()
    }

    /// Opens the microphone for the level meter in Settings, or stops.
    pub fn mic_monitor(&self, on: bool) {
        self.recorder.monitor(on);
    }

    /// The microphone's level now, 0.0 to 1.0.
    pub fn mic_level(&self) -> f32 {
        self.recorder.level()
    }

    /// Whether Yapp can record: working, no microphone, or failed with a reason.
    pub fn mic_health(&self) -> MicHealth {
        self.recorder.health()
    }

    fn apply_mic_mode(&self) {
        let s = self.settings.lock().unwrap().clone();
        self.recorder.keep_open(s.instant_start, s.microphone);
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    pub fn update_settings(&self, new: Settings) -> anyhow::Result<()> {
        let keep_history = new.keep_history;
        let folders = new.projects.clone();
        {
            // Saved under the lock, so the file and memory always end on the
            // same change when two arrive together.
            let mut current = self.settings.lock().unwrap();
            settings::save(&config_dir(&self.app), &new)?;
            if let Some(h) = self.hotkey.get() {
                h.set_shortcut(new.shortcut.clone());
            }
            *current = new;
        }
        self.projects.set_folders(&folders, self.projects_notify());
        if !keep_history {
            self.clear_history();
        }
        self.apply_mic_mode();
        self.emit_state(None);
        Ok(())
    }

    pub fn phase(&self) -> Phase {
        *self.phase.lock().unwrap()
    }

    fn handle(self: &Arc<Self>, event: Event) {
        let mode = self.settings.lock().unwrap().mode;
        let event = match event {
            Event::Hotkey(e) => e,
            // Keep what was captured before the disconnect.
            Event::MicLost if self.phase() == Phase::Recording => {
                return self.finish_recording(Duration::ZERO, Stop::User)
            }
            Event::MicLost => return,
            Event::Limit if self.phase() == Phase::Recording => {
                log::info!("recording stopped after {} minutes", MAX_RECORDING.as_secs() / 60);
                return self.finish_recording(Duration::ZERO, Stop::Limit);
            }
            Event::Limit => return,
            Event::System(e) => {
                // The user left: the shortcut's release will never arrive,
                // and nobody is talking to Yapp.
                if e.is_away() && self.phase() == Phase::Recording {
                    log::info!("recording cancelled: {}", e.label());
                    self.cancel_recording();
                }
                return;
            }
            Event::HotkeyHealth(h) => {
                *self.hotkey_health.lock().unwrap() = (h.clone(), Instant::now());
                let _ = self.app.emit("yapp://hotkey", h);
                return;
            }
            Event::MicHealth(h) => {
                let _ = self.app.emit("yapp://mic", h);
                return;
            }
        };
        match (event, mode, self.phase()) {
            (HotkeyEvent::Pressed, _, Phase::Idle) => self.start_recording(),
            (HotkeyEvent::Pressed, Mode::Toggle, Phase::Recording) => self.finish_recording(self.tail(), Stop::User),
            (HotkeyEvent::Released, Mode::Hold, Phase::Recording) => self.finish_recording(self.tail(), Stop::User),
            (HotkeyEvent::Cancelled, _, Phase::Recording) => self.cancel_recording(),
            _ => {}
        }
    }

    fn start_recording(self: &Arc<Self>) {
        if !self.model.lock().unwrap().installed {
            crate::show_settings(&self.app);
            self.emit_state(Some("Speech model missing. Open Settings to download it.".into()));
            return;
        }
        let (mic, beep) = {
            let s = self.settings.lock().unwrap();
            (s.microphone.clone(), s.start_sound)
        };
        // Show the overlay right away; it turns live once audio flows.
        *self.started.lock().unwrap() = Some(Instant::now());
        self.set_phase(Phase::Starting);
        if beep {
            // Opens the audio output while the microphone opens, so the tone
            // isn't lost to a slow output start.
            sound::prepare();
        }
        if let Err(e) = self.recorder.start(mic) {
            self.set_phase(Phase::Idle);
            log::warn!("recording not started: {e:#}");
            let health = MicHealth::from_error(&e);
            let reason = problem::mic_problem(&health).map(|p| p.text);
            self.emit_state_because(Some(health.message()), reason);
            return;
        }
        self.set_phase(Phase::Recording);
        if beep {
            sound::play_start();
        }
        // The tone waits for the microphone; a cold one can take a second.
        let live = self.started.lock().unwrap().map(|t| t.elapsed()).unwrap_or_default();
        log::info!("start: microphone live {} after the press", ms(live));
        self.spawn_level_meter();
        // Warm the engine while the user talks.
        self.ensure_engine_async();
        self.spawn_background();
    }

    /// Transcribes finished stretches of the recording while it goes on, so
    /// release only waits for the last one. Nothing happens before the
    /// recording is longer than one chunk.
    fn spawn_background(self: &Arc<Self>) {
        let (stop, stopped) = channel::<()>();
        let this = self.clone();
        let thread = std::thread::spawn(move || {
            use std::sync::mpsc::{RecvTimeoutError, TryRecvError};
            let first = Instant::now() + Duration::from_secs_f32(yapp_core::file::MAX_CHUNK_SECS);
            let mut next_preview = Instant::now();
            let mut recorded: Vec<f32> = Vec::new();
            let mut live: Option<Live> = None;
            // The clipboard is read here, after the microphone opened, so it
            // never delays the start. Release waits for this thread.
            this.copied.lock().unwrap().refresh();
            // A changed folder is read again in the background; this
            // dictation uses the index it has.
            this.projects.refresh_if_stale(this.projects_notify());
            let project = this.projects.index();
            // The Vocabulary words and copied names steer the decoder, as at release.
            let (phrases, rules, preview) = {
                let s = this.settings.lock().unwrap();
                let rules = s.vocabulary.iter().map(Into::into).collect::<Vec<yapp_core::vocab::Rule>>();
                (this.steering(&rules), rules, previewing(s.show_overlay, s.live_preview))
            };
            loop {
                if stopped.recv_timeout(CHUNK_POLL) != Err(RecvTimeoutError::Timeout) {
                    return live;
                }
                if !preview && Instant::now() < first {
                    continue;
                }
                let Some((more, rate)) = this.recorder.captured(recorded.len()) else { continue };
                let l = live.get_or_insert_with(|| Live::new(rate));
                if l.rate() != rate {
                    return live;
                }
                recorded.extend_from_slice(&more);
                while stopped.try_recv() == Err(TryRecvError::Empty) {
                    match l.step(&recorded, live::on_engine(phrases.clone(), || this.loaded_engine())) {
                        Ok(true) => {}
                        Ok(false) => break,
                        Err(e) => {
                            // The chunk is transcribed again at release.
                            log::warn!("dictation chunk failed: {e:#}");
                            break;
                        }
                    }
                }
                if !preview || Instant::now() < next_preview || stopped.try_recv() != Err(TryRecvError::Empty) {
                    continue;
                }
                let clock = Instant::now();
                let shown = l.preview(&recorded, live::on_engine(phrases.clone(), || this.loaded_engine()));
                next_preview = Instant::now() + preview_gap(clock.elapsed());
                match shown {
                    // A preview decoded as release came is dropped with the thread.
                    Ok(Some(p)) if stopped.try_recv() == Err(TryRecvError::Empty) => {
                        let p = live::shape_preview_with(&p, &rules, project.as_deref());
                        this.emit_preview(PreviewPayload { settled: p.settled, tail: p.tail });
                    }
                    Ok(_) => {}
                    // Engine errors hold no dictated text; release decodes everything again.
                    Err(e) => log::warn!("dictation preview failed: {e:#}"),
                }
            }
        });
        *self.background.lock().unwrap() = Some(Background { stop, thread });
    }

    /// The phrases that steer the decoder: the Vocabulary words, then the
    /// names in the latest copy.
    fn steering(&self, rules: &[yapp_core::vocab::Rule]) -> Vec<String> {
        let copied = self.copied.lock().unwrap().phrases().to_vec();
        let project = self.projects.index();
        pipeline::steering(rules, &copied, project.as_deref())
    }

    /// Tells the Settings page the folder counts changed.
    fn projects_notify(&self) -> projects::Notify {
        let (app, projects) = (self.app.clone(), self.projects.clone());
        Arc::new(move || {
            let _ = app.emit("yapp://projects", projects.status());
        })
    }

    /// One summary per linked folder, for Settings.
    pub fn project_status(&self) -> Vec<projects::Summary> {
        self.projects.status()
    }

    /// Reads the linked folders at startup.
    pub fn scan_projects(&self) {
        let folders = self.settings.lock().unwrap().projects.clone();
        self.projects.set_folders(&folders, self.projects_notify());
    }

    /// Stops the background transcription. A chunk in progress finishes on its
    /// own thread and is dropped.
    fn drop_background(&self) {
        self.background.lock().unwrap().take();
    }

    fn cancel_recording(&self) {
        self.drop_background();
        let _ = self.recorder.stop();
        self.set_phase(Phase::Idle);
    }

    /// The tail to record after release: none when the user already stopped
    /// talking, so only dictations cut off mid-word wait for it.
    fn tail(&self) -> Duration {
        if self.recorder.quiet_for() >= QUIET_AT_RELEASE {
            Duration::ZERO
        } else {
            TAIL
        }
    }

    /// Stops after `tail` more audio and transcribes. Presses during the tail
    /// are ignored, since the phase is already Transcribing.
    fn finish_recording(self: &Arc<Self>, tail: Duration, stop: Stop) {
        let released = Instant::now();
        let held = self.started.lock().unwrap().take().map(|t| t.elapsed()).unwrap_or_default();
        if self.settings.lock().unwrap().mode == Mode::Hold && held < MIN_HOLD {
            self.drop_background();
            let _ = self.recorder.stop();
            self.set_phase(Phase::Idle);
            return;
        }
        self.set_phase(Phase::Transcribing);
        // The app in front now gets the paste.
        let app = apps::foreground();
        let background = self.background.lock().unwrap().take();
        let this = self.clone();
        std::thread::spawn(move || {
            std::thread::sleep(tail);
            let recording = this.recorder.stop();
            // Release to here includes the tail.
            let stopped = released.elapsed();
            // Waits for a chunk still being transcribed.
            let live = background
                .and_then(|b| {
                    drop(b.stop);
                    b.thread.join().ok().flatten()
                })
                .filter(|l| l.rate() == recording.rate)
                .unwrap_or_else(|| Live::new(recording.rate));
            let (output, rules, snippets, remove_fillers, spoken_commands, style, save_clip, use_tidy) = {
                let s = this.settings.lock().unwrap();
                (
                    s.output,
                    s.vocabulary.iter().map(Into::into).collect::<Vec<_>>(),
                    s.snippets.iter().map(Into::into).collect::<Vec<_>>(),
                    s.remove_fillers,
                    s.spoken_commands,
                    s.style_for(app.as_ref().map(|a| a.id.as_str())),
                    s.save_recordings,
                    s.tidy,
                )
            };
            let tidy = if use_tidy { this.tidy_model() } else { None };
            let project = this.projects.index();
            let opts = pipeline::Options {
                remove_fillers,
                spoken_commands,
                rules: &rules,
                snippets: &snippets,
                style,
                tidy: tidy.as_deref(),
                project: project.as_deref(),
            };
            // Release to here: the tail, stopping the recorder, the phase change and the thread start.
            let begun = released.elapsed();
            let mut t = Timings::default();
            let mut trace = Trace::default();
            let result = live.finish(
                &recording.samples,
                &opts,
                live::on_engine(this.steering(&rules), || this.loaded_engine()),
                &mut t,
                &mut trace,
            );
            // Release to here: everything the user waited for before the text.
            let transcribed = released.elapsed();
            if let (Some(a), Ok(Some(_))) = (&app, &result) {
                if let Err(e) = apps::remember(&config_dir(&this.app), a) {
                    log::warn!("couldn't remember the app: {e:#}");
                }
            }
            if save_clip {
                if let Ok(out) = &result {
                    let clip = ClipParts { recording: &recording, trace: &trace, t: &t, app: app.as_ref(), style };
                    // A snippet's text is personal and lives only in settings.json.
                    this.save_clip(clip, if trace.snippet { None } else { out.as_deref() });
                }
            }
            match result {
                Ok(Some(text)) => {
                    let output = delivery(output, stop, permissions::accessibility_granted());
                    // Asked of the app in front now, not at release: Enter must
                    // not follow the user into an app without auto-send.
                    // The app is looked up only when some row can say yes, and
                    // without the settings lock: on macOS it can wait on a browser.
                    let any_auto_send = this.settings.lock().unwrap().app_styles.iter().any(|a| a.auto_send);
                    let front = (output == Output::Paste && any_auto_send).then(apps::foreground).flatten();
                    let auto_send = this.settings.lock().unwrap().auto_send(front.as_ref().map(|a| a.id.as_str()));
                    let key = key_after(output, trace.snippet, trace.action, true, auto_send);
                    let mut pt = paste::Timings::default();
                    let err = paste::deliver(&this.app, &text, output, key, &mut pt).err().map(|e| format!("{e:#}"));
                    let total = released.elapsed();
                    // Updating the history rebuilds the tray menu on the main
                    // thread, so it waits until the text is delivered.
                    let clock = Instant::now();
                    this.remember(&text);
                    // One line per dictation, timings only: the text can hold passwords.
                    log::info!(
                        "dictation: stop {}, start {}, {t}, transcribed after release {}, {}: {pt}, total {}, then history {}",
                        ms(stopped),
                        ms(begun),
                        ms(transcribed),
                        if output == crate::settings::Output::Paste { "paste" } else { "copy" },
                        ms(total),
                        ms(clock.elapsed()),
                    );
                    this.set_phase(Phase::Idle);
                    if err.is_some() {
                        this.emit_state(err);
                    } else if stop == Stop::Limit {
                        this.emit_notice(LIMIT_COPIED);
                    } else if !permissions::accessibility_granted() {
                        this.emit_state(Some("Copied. Allow Accessibility in Settings so Yapp can paste.".into()));
                    }
                }
                Ok(None) => {
                    // "press enter" on its own leaves no text, only the key.
                    // Without Accessibility that key cannot be pressed; say so.
                    let blocked = !permissions::accessibility_granted()
                        && key_after(delivery(output, stop, true), trace.snippet, trace.action, false, false).is_some();
                    let output = delivery(output, stop, permissions::accessibility_granted());
                    let err = key_after(output, trace.snippet, trace.action, false, false)
                        .and_then(|k| paste::press(k).err())
                        .map(|e| format!("{e:#}"))
                        .or_else(|| blocked.then(|| "Allow Accessibility in Settings so Yapp can press the key.".into()));
                    log::info!(
                        "dictation: no text, stop {}, start {}, {t}, total {}",
                        ms(stopped),
                        ms(begun),
                        ms(released.elapsed())
                    );
                    this.set_phase(Phase::Idle);
                    if stop == Stop::Limit {
                        this.emit_notice(LIMIT_NO_SPEECH);
                    } else if err.is_some() {
                        this.emit_state(err);
                    }
                }
                Err(e) => {
                    this.set_phase(Phase::Idle);
                    this.emit_state(Some(format!("Transcription failed: {e:#}")));
                }
            }
        });
    }

    /// Saves a dictation to the test lab. Runs after the text is delivered, so
    /// it never slows a dictation down.
    fn save_clip(&self, c: ClipParts, output: Option<&str>) {
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let info = yapp_core::lab::ClipInfo {
            at,
            output: output.map(str::to_string),
            transcript: c.trace.transcript.clone(),
            mic: c.recording.device.clone(),
            app: c.app.map(|a| a.id.clone()).unwrap_or_default(),
            app_name: c.app.map(|a| a.name.clone()).unwrap_or_default(),
            style: c.style,
            loudest_db: c.t.loudest_db,
            audio_secs: c.t.audio.as_secs_f32(),
            speech_secs: c.t.speech.as_secs_f32(),
            timings: c.t.to_string(),
            ..Default::default()
        };
        let root = lab::root(&data_dir(&self.app));
        match yapp_core::lab::save_new(&root, &info, &c.recording.samples, c.recording.rate, c.trace) {
            Ok(_) => {
                let _ = self.app.emit("yapp://lab", ());
            }
            Err(e) => log::warn!("couldn't save the recording to the test lab: {e:#}"),
        }
    }

    /// Runs every marked test lab clip again with the current settings and
    /// each clip's own style.
    pub fn lab_rerun(&self) -> anyhow::Result<Vec<lab::Rerun>> {
        let data = data_dir(&self.app);
        let (rules, remove_fillers, spoken_commands, use_tidy) = {
            let s = self.settings.lock().unwrap();
            (
                s.vocabulary.iter().map(Into::into).collect::<Vec<_>>(),
                s.remove_fillers,
                s.spoken_commands,
                s.tidy,
            )
        };
        let tidy = if use_tidy { self.tidy_model() } else { None };
        let mut out = Vec::new();
        for clip in lab::list(&data) {
            let Some(expected) = clip.info.expected.clone() else { continue };
            // Snippets are left out: the lab scores what the model heard, and
            // a snippet's text must not reach the clip list.
            let opts = pipeline::Options {
                remove_fillers,
                spoken_commands,
                rules: &rules,
                snippets: &[],
                style: clip.info.style,
                tidy: tidy.as_deref(),
                project: None,
            };
            let (output, _) = yapp_core::lab::rerun(&lab::dir(&data, &clip.id)?, &opts, || self.loaded_engine())?;
            let (errors, words) = yapp_core::score::errors(&expected, output.as_deref().unwrap_or(""));
            out.push(lab::Rerun { id: clip.id, output, errors, words });
        }
        Ok(out)
    }

    /// Sample entries for the Styles list.
    #[cfg(debug_assertions)]
    pub fn seed_apps(&self) {
        let samples: [(&str, &str); 3] = if cfg!(windows) {
            [("notepad.exe", "Notepad"), ("windowsterminal.exe", "Windows Terminal"), ("slack.exe", "Slack")]
        } else {
            [("com.apple.textedit", "TextEdit"), ("com.apple.terminal", "Terminal"), ("com.tinyspeck.slackmacgap", "Slack")]
        };
        for (id, name) in samples {
            let app = apps::App { id: id.into(), name: name.into() };
            if let Err(e) = apps::remember(&config_dir(&self.app), &app) {
                log::warn!("--seed-apps: {e:#}");
            }
        }
    }

    /// Three sample linked folders for pictures: one ready, one switched off
    /// and one that is gone.
    #[cfg(debug_assertions)]
    pub fn seed_projects(&self) {
        let root = std::env::temp_dir().join("yapp-demo-projects");
        let ready = root.join("dictation-app");
        let off = root.join("notes-site");
        for (dir, file) in [(&ready, "controller.rs"), (&ready, "settings.tsx"), (&off, "index.ts")] {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(dir.join(file), "fn start_recording() {}\n");
        }
        let row = |p: &std::path::Path, enabled| settings::ProjectFolder { path: p.to_string_lossy().into_owned(), enabled };
        let mut s = self.settings();
        s.projects = vec![row(&ready, true), row(&off, false), row(&root.join("old-api"), true)];
        if let Err(e) = self.update_settings(s) {
            log::warn!("--seed-projects: {e:#}");
        }
    }

    /// Apps Yapp has typed into, newest first, with the style each gets.
    pub fn apps(&self) -> Vec<AppRow> {
        let s = self.settings.lock().unwrap().clone();
        apps::load(&config_dir(&self.app))
            .into_iter()
            .map(|a| AppRow {
                style: s.style_for(Some(&a.id)).unwrap_or_default(),
                built_in: apps::default_style(&a.id),
                id: a.id,
                name: a.name,
            })
            .collect()
    }

    /// The engine, under its lock, loading it first if it is not loaded yet.
    pub(crate) fn loaded_engine(&self) -> anyhow::Result<LoadedEngine<'_>> {
        let mut guard = self.engine.lock().unwrap();
        if guard.is_none() {
            *guard = Some(Engine::load(&models::model_dir(&data_dir(&self.app)))?);
            self.model.lock().unwrap().loaded = true;
        }
        Ok(LoadedEngine(guard))
    }

    /// The tidy model, loading it first when it is installed and not loaded.
    /// None when it is missing or fails to load; dictation then goes on
    /// without it.
    pub(crate) fn tidy_model(&self) -> Option<Arc<Mutex<Tidy>>> {
        let mut guard = self.tidy.lock().unwrap();
        if guard.is_none() && self.model.lock().unwrap().tidy_installed {
            let clock = Instant::now();
            match Tidy::load(&tidy_model::dir(&data_dir(&self.app))) {
                Ok(t) => {
                    log::info!("tidy: load {}", ms(clock.elapsed()));
                    *guard = Some(Arc::new(Mutex::new(t)));
                }
                Err(e) => {
                    log::warn!("tidy model failed to load: {e:#}");
                    self.model.lock().unwrap().tidy_installed = false;
                }
            }
        }
        guard.clone()
    }

    /// Swaps a downloaded tidy model in. Holds the model lock throughout, so
    /// no dictation loads a half-moved model, and first waits for dictations
    /// already using the old model to let go of it: on Windows its files
    /// can't be moved while open.
    fn install_tidy(&self) -> anyhow::Result<()> {
        let mut guard = self.tidy.lock().unwrap();
        if let Some(old) = guard.take() {
            let until = Instant::now() + Duration::from_secs(10);
            while Arc::strong_count(&old) > 1 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        tidy_model::install(&data_dir(&self.app))
    }

    /// Reads the published tidy manifest in the background, to size the
    /// download and to offer Update when a newer model is out.
    pub fn check_tidy_update(self: &Arc<Self>) {
        let this = self.clone();
        let downloads = self.tidy_downloads.load(Ordering::SeqCst);
        std::thread::spawn(move || {
            let remote = match tidy_model::fetch() {
                Ok(m) => m,
                Err(e) => {
                    log::info!("tidy: couldn't read the published manifest: {e:#}");
                    return;
                }
            };
            let data = data_dir(&this.app);
            let update = tidy_model::installed(&data) && !tidy_model::current(&data, &remote);
            log::info!("tidy: published model {}", if update { "is newer" } else { "matches" });
            {
                let mut m = this.model.lock().unwrap();
                // A download that started meanwhile knows better.
                if m.downloading || this.tidy_downloads.load(Ordering::SeqCst) != downloads {
                    return;
                }
                m.tidy_size = remote.size();
                m.total = models::speech_size() + remote.size();
                m.tidy_update = update;
            }
            *this.tidy_remote.lock().unwrap() = Some(remote);
            this.emit_model();
        });
    }

    /// Loads the engine in the background if the model is installed.
    pub fn ensure_engine_async(self: &Arc<Self>) {
        {
            let m = self.model.lock().unwrap();
            if !m.installed || m.loaded {
                return;
            }
        }
        let this = self.clone();
        std::thread::spawn(move || {
            let mut guard = this.engine.lock().unwrap();
            if guard.is_some() {
                return;
            }
            let clock = Instant::now();
            match Engine::load(&models::model_dir(&data_dir(&this.app))) {
                Ok(mut engine) => {
                    let loaded = clock.elapsed();
                    let clock = Instant::now();
                    if let Err(e) = engine.warm_up() {
                        log::warn!("engine warm-up failed: {e:#}");
                    }
                    log::info!("engine: load {}, warm-up {}", ms(loaded), ms(clock.elapsed()));
                    *guard = Some(engine);
                    this.model.lock().unwrap().loaded = true;
                }
                Err(e) => this.model.lock().unwrap().error = Some(format!("{e:#}")),
            }
            drop(guard);
            if this.settings.lock().unwrap().tidy {
                this.tidy_model();
            }
            this.emit_model();
        });
    }

    fn spawn_level_meter(self: &Arc<Self>) {
        let this = self.clone();
        std::thread::spawn(move || {
            let mut limit_sent = false;
            while this.phase() == Phase::Recording {
                let ran = this.started.lock().unwrap().map(|t| t.elapsed()).unwrap_or_default();
                if !limit_sent && over_limit(ran) {
                    limit_sent = true;
                    if let Some(tx) = this.events.get() {
                        let _ = tx.send(Event::Limit);
                    }
                }
                let _ = this.app.emit_to("overlay", "yapp://level", this.recorder.level());
                if this.recorder.take_lost() {
                    if let Some(tx) = this.events.get() {
                        let _ = tx.send(Event::MicLost);
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }

    fn set_phase(&self, phase: Phase) {
        *self.phase.lock().unwrap() = phase;
        if let Some(h) = self.hotkey.get() {
            h.set_recording(phase == Phase::Recording);
        }
        if let Some(t) = self.tray.get() {
            t.set_phase(phase);
        }
        // Asked before the state goes out, so a fast answer is never taken
        // for silence (and its wait is timed from here).
        if phase == Phase::Starting && self.settings.lock().unwrap().show_overlay {
            self.check_overlay();
        }
        self.emit_state(None);
        if clears_preview(phase) {
            self.emit_preview(PreviewPayload::default());
        }
    }

    /// Puts the overlay window back on screen and on top, and reloads its
    /// page if it does not answer the state just sent.
    fn check_overlay(&self) {
        overlay::place_soon(&self.app);
        self.overlay.lock().unwrap().ask(Instant::now());
        let app = self.app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(overlay::ANSWER_WAIT);
            let Some(ctl) = app.try_state::<Arc<Controller>>() else { return };
            if ctl.overlay.lock().unwrap().take_silent(Instant::now(), overlay::ANSWER_WAIT) {
                log::warn!("overlay: page did not answer a recording start; reloading it");
                overlay::reload(&app);
            }
        });
    }

    /// The overlay page answered; returns what it should show now.
    pub fn overlay_seen(&self) -> StatePayload {
        if let Some(waited) = self.overlay.lock().unwrap().answered(Instant::now()) {
            log::info!("start: overlay showed it {} after the press", ms(waited));
        }
        self.state_payload(None, None, None)
    }

    /// Sends the words heard so far to the overlay alone.
    fn emit_preview(&self, preview: PreviewPayload) {
        let _ = self.app.emit_to("overlay", "yapp://preview", preview);
    }

    /// Shows the overlay as if a long dictation were being heard, with a
    /// settled part and a tail, or as if the microphone were still waking
    /// (`Phase::Starting`, no words), for pictures without a microphone.
    /// Only the overlay is told; the controller stays idle. Repeats so a
    /// page that loads late still gets it.
    #[cfg(debug_assertions)]
    pub fn seed_preview_overlay(self: &Arc<Self>, phase: Phase) {
        let this = self.clone();
        std::thread::spawn(move || loop {
            let state = StatePayload {
                phase,
                error: None,
                notice: None,
                show_overlay: true,
                problem: None,
            };
            let _ = this.app.emit_to("overlay", "yapp://state", state);
            let _ = this.app.emit_to("overlay", "yapp://level", 0.35f32);
            if phase == Phase::Recording {
                this.emit_preview(PreviewPayload {
                settled: "Can we move the design review to Thursday afternoon? I still need to finish the onboarding mockups, \
                    write up the notes from the last research session and get feedback from the team before we present."
                    .into(),
                tail: "Let's also invite Priya so she can".into(),
                });
            }
            std::thread::sleep(Duration::from_millis(700));
        });
    }

    pub fn emit_state(&self, error: Option<String>) {
        let reason = error.as_ref().and_then(|_| self.find_problem()).map(|p| p.text);
        self.emit_state_because(error, reason);
    }

    /// Shows a message on the overlay that is not a failure of the app.
    fn emit_notice(&self, text: &str) {
        log::info!("{text}");
        self.send_state(None, Some(text.to_string()), None);
    }

    /// `reason` is the short sentence for the overlay when the failure has a
    /// known cause; without one the overlay keeps its generic message.
    fn emit_state_because(&self, error: Option<String>, reason: Option<String>) {
        if let Some(e) = &error {
            log::warn!("{e}");
        }
        self.send_state(error, None, reason);
    }

    fn send_state(&self, error: Option<String>, notice: Option<String>, reason: Option<String>) {
        let _ = self.app.emit("yapp://state", self.state_payload(error, notice, reason));
    }

    fn state_payload(&self, error: Option<String>, notice: Option<String>, reason: Option<String>) -> StatePayload {
        StatePayload {
            phase: self.phase(),
            error,
            notice,
            show_overlay: self.settings.lock().unwrap().show_overlay,
            problem: reason,
        }
    }

    /// Recent dictations, newest first.
    pub fn history(&self) -> Vec<Entry> {
        self.history.lock().unwrap().entries()
    }

    /// Adds a delivered transcript to the history, when history is on.
    fn remember(&self, text: &str) {
        if !self.settings.lock().unwrap().keep_history {
            return;
        }
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        if self.history.lock().unwrap().push(text, at) {
            self.history_changed();
        }
    }

    pub fn clear_history(&self) {
        let had = {
            let mut h = self.history.lock().unwrap();
            let had = !h.is_empty();
            h.clear();
            had
        };
        if had {
            self.history_changed();
        }
    }

    /// Removes one entry from the history, by its time.
    pub fn delete_history_item(&self, at: u64) {
        if self.history.lock().unwrap().remove(at) {
            self.history_changed();
        }
    }

    /// Copies one entry's full text to the clipboard. Copy only, no paste.
    pub fn copy_history_item(&self, at: u64) -> anyhow::Result<()> {
        let text = self
            .history
            .lock()
            .unwrap()
            .find(at)
            .map(|e| e.text.clone())
            .ok_or_else(|| anyhow::anyhow!("That dictation is no longer in the history."))?;
        self.app.clipboard().write_text(text)?;
        crate::clipboard::mark_ours();
        Ok(())
    }

    /// Replaces one entry's text with the user's correction, in memory only,
    /// and returns the vocabulary rules that would have made it. Never logs
    /// either text.
    pub fn correct_history_item(&self, at: u64, text: &str) -> anyhow::Result<Vec<VocabRule>> {
        anyhow::ensure!(!text.trim().is_empty(), "A dictation can't be left empty.");
        let dictated = self
            .history
            .lock()
            .unwrap()
            .replace(at, text)
            .ok_or_else(|| anyhow::anyhow!("That dictation is no longer in the history."))?;
        self.history_changed();
        let rules: Vec<_> = self.settings.lock().unwrap().vocabulary.iter().map(Into::into).collect();
        let proposed = yapp_core::vocab::propose(&dictated, text, &rules);
        log::info!("history: corrected a dictation, {} rules proposed", proposed.len());
        Ok(proposed.into_iter().map(|r| VocabRule { heard: r.heard, written: r.written }).collect())
    }

    fn history_changed(&self) {
        let entries = self.history();
        if let Some(t) = self.tray.get() {
            t.set_history(&entries);
        }
        let _ = self.app.emit("yapp://history", entries);
    }

    #[cfg(debug_assertions)]
    pub fn seed_history(&self) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let samples = [
            ("Can we move the design review to Thursday afternoon? I still need to finish the onboarding mockups and get feedback from the team before we present.", 3 * 3_600_000),
            ("Remember to renew the domain before the end of the month.", 26 * 60_000),
            ("Thanks for the quick turnaround on this, it looks great.", 2 * 60_000),
        ];
        let mut h = self.history.lock().unwrap();
        for (text, ago) in samples {
            h.push(text, now - ago);
        }
        drop(h);
        self.history_changed();
    }

    pub fn model_status(&self) -> ModelStatus {
        self.model.lock().unwrap().clone()
    }

    fn emit_model(&self) {
        let _ = self.app.emit("yapp://model", self.model_status());
    }

    /// Downloads what is missing: the speech model, the tidy model, or a
    /// newer tidy model.
    pub fn start_download(self: &Arc<Self>) {
        {
            let mut m = self.model.lock().unwrap();
            if m.downloading || (m.installed && m.tidy_installed && !m.tidy_update) {
                return;
            }
            m.downloading = true;
            m.downloaded = 0;
            m.error = None;
        }
        self.tidy_downloads.fetch_add(1, Ordering::SeqCst);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel_download.lock().unwrap() = Some(cancel.clone());
        self.emit_model();
        let this = self.clone();
        std::thread::spawn(move || {
            let data = data_dir(&this.app);
            let speech = models::speech_size();
            let report = |done: u64| {
                this.model.lock().unwrap().downloaded = done;
                this.emit_model();
            };
            let mut result = models::download(&data, cancel.clone(), |done, _| report(done));
            let (tidy_wanted, cached) = {
                let m = this.model.lock().unwrap();
                (!m.tidy_installed || m.tidy_update, this.tidy_remote.lock().unwrap().clone())
            };
            if result.is_ok() && tidy_wanted {
                result = match cached.map(Ok).unwrap_or_else(tidy_model::fetch) {
                    Ok(remote) => {
                        this.model.lock().unwrap().total = speech + remote.size();
                        let r = tidy_model::download(&data, &remote, cancel, |done, _| report(speech + done))
                            .and_then(|()| {
                                this.install_tidy().map_err(|e| {
                                    log::warn!("tidy: couldn't swap in the new model: {e:#}");
                                    models::DownloadError::Failed(
                                        "The new tidy model is downloaded and goes in when Yapp restarts.".into(),
                                    )
                                })
                            });
                        *this.tidy_remote.lock().unwrap() = Some(remote);
                        r
                    }
                    Err(e) => {
                        log::warn!("tidy: couldn't read the published manifest: {e:#}");
                        Err(models::DownloadError::Failed("Couldn't reach the tidy model. Try again.".into()))
                    }
                };
            }
            {
                let mut m = this.model.lock().unwrap();
                m.downloading = false;
                // The speech model may be in place even when the tidy model failed.
                m.installed = models::is_installed(&data);
                m.tidy_installed = tidy_model::installed(&data);
                if result.is_ok() {
                    m.tidy_update = false;
                }
                match result {
                    Ok(()) | Err(models::DownloadError::Cancelled) => {}
                    Err(e) => m.error = Some(e.to_string()),
                }
            }
            this.emit_model();
            this.ensure_engine_async();
        });
    }

    pub fn cancel_download(&self) {
        if let Some(c) = self.cancel_download.lock().unwrap().take() {
            c.store(true, Ordering::Relaxed);
        }
    }
}

pub fn data_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path().app_data_dir().expect("app data dir")
}

pub fn config_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path().app_config_dir().expect("app config dir")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_decoding_needs_both_switches_on() {
        assert!(previewing(true, true));
        assert!(!previewing(false, true));
        assert!(!previewing(true, false));
    }

    #[test]
    fn previews_wait_twice_the_last_decode_and_at_least_a_second() {
        assert_eq!(preview_gap(Duration::from_millis(100)), Duration::from_secs(1));
        assert_eq!(preview_gap(Duration::from_millis(900)), Duration::from_millis(1800));
    }

    #[test]
    fn preview_clears_on_start_and_idle_but_stays_while_transcribing() {
        assert!(clears_preview(Phase::Starting) && clears_preview(Phase::Idle));
        assert!(!clears_preview(Phase::Recording) && !clears_preview(Phase::Transcribing));
    }

    #[test]
    fn a_recording_at_the_limit_stops_and_is_copied_not_pasted() {
        assert!(!over_limit(MAX_RECORDING - Duration::from_millis(1)));
        assert!(over_limit(MAX_RECORDING));
        assert_eq!(delivery(Output::Paste, Stop::Limit, true), Output::Copy);
        assert_eq!(delivery(Output::Paste, Stop::User, true), Output::Paste);
    }

    #[test]
    fn only_a_pasted_dictation_presses_a_key() {
        use KeyAction::{Enter, Tab};
        assert_eq!(key_after(Output::Paste, false, Some(Tab), true, true), Some(Tab));
        assert_eq!(key_after(Output::Paste, false, None, true, true), Some(Enter));
        assert_eq!(key_after(Output::Paste, false, Some(Enter), false, false), Some(Enter));
        assert_eq!(key_after(Output::Paste, false, None, false, true), None);
        assert_eq!(key_after(Output::Paste, true, None, true, true), None);
        assert_eq!(key_after(Output::Copy, false, Some(Enter), true, true), None);
    }
}
