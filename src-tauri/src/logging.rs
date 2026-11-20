//! A small logger that writes to stderr and to `yapp.log` in the app log
//! folder, so shortcut and microphone problems can be read after the fact.
//! Transcripts are never logged.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use log::{Level, LevelFilter, Log, Metadata, Record};

/// A log larger than this is started afresh at launch.
const MAX_SIZE: u64 = 1024 * 1024;

struct Logger {
    file: Mutex<Option<File>>,
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Info && metadata.target().starts_with("yapp")
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let line = format!("{ms} {} {}: {}\n", record.level(), record.target(), record.args());
        eprint!("{line}");
        if let Ok(mut file) = self.file.lock() {
            if let Some(f) = file.as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }

    fn flush(&self) {}
}

/// Installs the logger. Logging still goes to stderr when the file can't open.
pub fn init(dir: &Path) {
    let path = dir.join("yapp.log");
    let fresh = std::fs::metadata(&path).map(|m| m.len() > MAX_SIZE).unwrap_or(false);
    let file = std::fs::create_dir_all(dir)
        .and_then(|_| OpenOptions::new().create(true).append(!fresh).write(true).truncate(fresh).open(&path))
        .ok();
    let logger = Box::leak(Box::new(Logger { file: Mutex::new(file) }));
    if log::set_logger(logger).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
    log::info!("Yapp started, log at {}", path.display());
}
