//! Transcribes an audio or video file picked on the Transcribe page, one file
//! at a time, on its own thread. The transcript stays in memory: it is written
//! to disk only when the user saves it, and never logged.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::DialogExt;
use yapp_core::file::{self, Outcome};
use yapp_core::pipeline::ms;
use yapp_core::{decode, SAMPLE_RATE};

use crate::controller::Controller;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paragraph {
    /// Start in the file, as m:ss or h:mm:ss.
    pub at: String,
    pub text: String,
}

/// What the Transcribe page shows.
#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FileJob {
    Idle,
    /// `total_secs` is 0 while the file is still being read.
    Running { name: String, done_secs: f32, total_secs: f32 },
    Done { name: String, paragraphs: Vec<Paragraph>, markdown: String },
    Error { name: String, message: String },
}

pub struct FileJobs {
    app: AppHandle,
    job: Mutex<FileJob>,
    cancel: Mutex<Option<Arc<AtomicBool>>>,
}

impl FileJobs {
    pub fn new(app: AppHandle) -> Arc<Self> {
        Arc::new(Self { app, job: Mutex::new(FileJob::Idle), cancel: Mutex::new(None) })
    }

    pub fn current(&self) -> FileJob {
        self.job.lock().unwrap().clone()
    }

    fn set(&self, job: FileJob) {
        *self.job.lock().unwrap() = job.clone();
        let _ = self.app.emit("yapp://file", job);
    }

    /// Starts transcribing `path`. Refused while another file is running or
    /// the speech model is not installed.
    pub fn start(self: &Arc<Self>, ctl: Arc<Controller>, path: PathBuf) -> Result<(), String> {
        if !ctl.model_status().installed {
            return Err("Download the speech model on Home first.".into());
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut job = self.job.lock().unwrap();
            if matches!(*job, FileJob::Running { .. }) {
                return Err("One file at a time.".into());
            }
            *job = FileJob::Running { name: name.clone(), done_secs: 0.0, total_secs: 0.0 };
            *self.cancel.lock().unwrap() = Some(cancel.clone());
        }
        let _ = self.app.emit("yapp://file", self.current());
        let this = self.clone();
        std::thread::spawn(move || {
            let job = this.run(&ctl, &path, &name, &cancel);
            this.cancel.lock().unwrap().take();
            this.set(job);
        });
        Ok(())
    }

    fn run(&self, ctl: &Controller, path: &Path, name: &str, cancel: &AtomicBool) -> FileJob {
        let fail = |message: String| FileJob::Error { name: name.to_string(), message };
        let clock = Instant::now();
        let samples = match decode::decode_file(path) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("file job: couldn't read the file after {}: {e:#}", ms(clock.elapsed()));
                return fail(read_error(&format!("{e:#}")));
            }
        };
        let decoded = clock.elapsed();
        let total_secs = samples.len() as f32 / SAMPLE_RATE as f32;
        if cancel.load(Ordering::Relaxed) {
            log::info!("file job: cancelled while reading {total_secs:.1} s of audio");
            return FileJob::Idle;
        }
        if total_secs < 0.1 {
            return fail(format!("{name} has no audio in it."));
        }
        log::info!("file job: {total_secs:.1} s of audio, decoded in {}", ms(decoded));
        self.set(FileJob::Running { name: name.to_string(), done_secs: 0.0, total_secs });

        let rules: Vec<_> = ctl.settings().vocabulary.iter().map(Into::into).collect();
        let opts = file::Options { rules: &rules, ..Default::default() };
        let mut chunks = 0usize;
        let mut done_secs = 0.0;
        let result = file::transcribe(
            &samples,
            &opts,
            || ctl.loaded_engine(),
            |p, _| {
                chunks += 1;
                done_secs = p.done_secs;
                self.set(FileJob::Running { name: name.to_string(), done_secs: p.done_secs, total_secs: p.total_secs });
            },
            cancel,
        );
        let took = ms(clock.elapsed());
        match result {
            Ok(Outcome::Done(t)) => {
                log::info!(
                    "file job: done, {chunks} chunks, {} paragraphs of {total_secs:.1} s in {took}",
                    t.paragraphs.len()
                );
                let hours = t.duration_secs >= 3600.0;
                let paragraphs = t
                    .paragraphs
                    .iter()
                    .map(|p| Paragraph { at: file::timestamp(p.start_secs, hours), text: p.text.clone() })
                    .collect();
                FileJob::Done { name: name.to_string(), paragraphs, markdown: file::to_markdown(&t, name) }
            }
            Ok(Outcome::Cancelled) => {
                log::info!("file job: cancelled after {chunks} chunks, {done_secs:.1} of {total_secs:.1} s, in {took}");
                FileJob::Idle
            }
            Err(e) => {
                log::warn!("file job: transcription failed after {chunks} chunks in {took}: {e:#}");
                fail(format!("Transcription failed: {e:#}"))
            }
        }
    }

    /// Stops the running job before its next chunk. The page goes back to
    /// empty with no error.
    pub fn cancel(&self) {
        if let Some(c) = self.cancel.lock().unwrap().as_ref() {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// Forgets a finished transcript or an error, for the next file.
    pub fn clear(&self) {
        let mut job = self.job.lock().unwrap();
        if !matches!(*job, FileJob::Running { .. }) {
            *job = FileJob::Idle;
            drop(job);
            let _ = self.app.emit("yapp://file", FileJob::Idle);
        }
    }

    fn done(&self) -> Option<(String, String)> {
        match &*self.job.lock().unwrap() {
            FileJob::Done { name, markdown, .. } => Some((name.clone(), markdown.clone())),
            _ => None,
        }
    }

    /// Copies the whole transcript, as Markdown, to the clipboard.
    pub fn copy(&self) -> Result<(), String> {
        let (_, md) = self.done().ok_or("There is no transcript to copy.")?;
        self.app.clipboard().write_text(md).map_err(|e| e.to_string())?;
        crate::clipboard::mark_ours();
        Ok(())
    }

    /// Asks where to save the transcript and writes it there. Returns the
    /// saved file's name, or None when the user cancelled. Blocks on the
    /// dialog, so it must not run on the main thread.
    pub fn save(&self) -> Result<Option<String>, String> {
        let (name, md) = self.done().ok_or("There is no transcript to save.")?;
        let Some(target) = self
            .app
            .dialog()
            .file()
            .set_file_name(markdown_name(&name))
            .add_filter("Markdown", &["md"])
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let target = target.into_path().map_err(|e| e.to_string())?;
        std::fs::write(&target, md).map_err(|e| format!("Couldn't save the transcript: {e}"))?;
        Ok(Some(target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()))
    }

    /// Asks for a file to transcribe and starts it.
    pub fn choose(self: &Arc<Self>, ctl: Arc<Controller>) -> Result<(), String> {
        let Some(picked) = self
            .app
            .dialog()
            .file()
            .add_filter("Audio or video", &["m4a", "mp3", "wav", "mp4"])
            .blocking_pick_file()
        else {
            return Ok(());
        };
        self.start(ctl, picked.into_path().map_err(|e| e.to_string())?)
    }
}

/// The save dialog's default name: the source file's name with .md.
fn markdown_name(source: &str) -> String {
    let stem = Path::new(source).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{}.md", if stem.is_empty() { "Transcript" } else { &stem })
}

/// The decoder's message as a sentence, for the page. It starts with the file
/// name, which keeps its own case.
fn read_error(message: &str) -> String {
    if message.is_empty() { "Yapp couldn't read this file.".into() } else { format!("{message}.") }
}
