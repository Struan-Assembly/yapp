//! Downloads the speech model, and the tidy model that removes false starts
//! and corrected words, into the app data directory.

use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;


/// Folder name for the installed model.
pub const MODEL_ID: &str = "parakeet-tdt-0.6b-v3-int8";

/// Where model files are downloaded from: Yapp's own Hugging Face repo.
pub const BASE_URL: &str = "https://huggingface.co/struan-assembly/yapp-parakeet-tdt-0.6b-v3/resolve/main";

/// Each file and its exact size in bytes.
pub const FILES: [(&str, u64); 4] = [
    ("nemo128.onnx", 139_764),
    ("encoder-model.int8.onnx", 652_183_999),
    ("decoder_joint-model.int8.onnx", 18_202_004),
    ("vocab.txt", 93_939),
];

/// Folder name for the installed tidy model.
pub const TIDY_ID: &str = "yapp-tidy-v2";

/// Earlier tidy models, used until the current one is downloaded and then
/// deleted. Same files and sizes as [`TIDY_FILES`].
const OLD_TIDY_IDS: [&str; 1] = ["yapp-tidy-v1"];

/// Where the tidy model is downloaded from: Yapp's own Hugging Face repo.
/// The repo root holds v1 for Yapp 0.14.0 and 0.15.0.
pub const TIDY_URL: &str = "https://huggingface.co/struan-assembly/yapp-tidy/resolve/main/v2";

/// Each tidy model file and its exact size in bytes.
pub const TIDY_FILES: [(&str, u64); 3] = [
    ("tagger.onnx", 164_422_987),
    ("tokenizer.json", 3_583_228),
    ("config.json", 2_671),
];

/// Both models together, as the first download fetches them.
pub fn total_size() -> u64 {
    FILES.iter().chain(TIDY_FILES.iter()).map(|(_, s)| s).sum()
}

pub fn tidy_size() -> u64 {
    TIDY_FILES.iter().map(|(_, s)| s).sum()
}

pub fn tidy_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join(TIDY_ID)
}

pub fn tidy_installed(data_dir: &Path) -> bool {
    has_tidy_files(&tidy_dir(data_dir))
}

fn has_tidy_files(dir: &Path) -> bool {
    TIDY_FILES.iter().all(|(name, size)| {
        std::fs::metadata(dir.join(name)).map(|m| m.len() == *size).unwrap_or(false)
    })
}

/// An earlier tidy model that is still installed, to use until the current
/// one is downloaded.
pub fn old_tidy_dir(data_dir: &Path) -> Option<PathBuf> {
    OLD_TIDY_IDS.iter().map(|id| data_dir.join("models").join(id)).find(|d| has_tidy_files(d))
}

/// Deletes earlier tidy models once the current one is installed.
pub fn remove_old_tidy(data_dir: &Path) {
    if tidy_installed(data_dir) {
        for id in OLD_TIDY_IDS {
            let _ = std::fs::remove_dir_all(data_dir.join("models").join(id));
        }
    }
}

pub fn model_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join(MODEL_ID)
}

pub fn is_installed(data_dir: &Path) -> bool {
    let dir = model_dir(data_dir);
    FILES.iter().all(|(name, size)| {
        std::fs::metadata(dir.join(name)).map(|m| m.len() == *size).unwrap_or(false)
    })
}

/// How long a download may go without receiving a byte before it counts as
/// stalled. There is no total timeout: the encoder is 652 MB and a slow link
/// is allowed to take as long as it needs while bytes keep arriving.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(20);

/// How often a waiting download looks at the cancel flag.
const POLL: Duration = Duration::from_millis(200);

/// Why a download ended without finishing.
#[derive(Debug, PartialEq, Eq)]
pub enum DownloadError {
    /// The user pressed Cancel. Not an error to show.
    Cancelled,
    /// Plain-words text for Settings.
    Failed(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Cancelled => write!(f, "Download cancelled."),
            DownloadError::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for DownloadError {}

/// What went wrong inside one attempt, before it is put into words.
#[derive(Debug, PartialEq, Eq)]
enum Fault {
    Stalled,
    Network,
    Http(u16),
    Disk,
    TooBig,
}

/// Where to continue a partial file: its length when it is shorter than the
/// final size, otherwise from the start (a part as long as the file, or
/// longer, cannot be trusted).
pub fn resume_offset(part_len: u64, size: u64) -> u64 {
    if part_len < size {
        part_len
    } else {
        0
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    /// 206: the body continues the part file.
    Append,
    /// 200: the server ignored the Range header; the body is the whole file.
    Restart,
    /// 416: the range is not satisfiable; drop the part and ask again.
    Retry,
    Fail(u16),
}

/// Reads the server's answer to a request that asked to continue from `offset`.
fn classify(status: u16, offset: u64) -> Reply {
    match status {
        206 if offset > 0 => Reply::Append,
        200 | 206 => Reply::Restart,
        416 if offset > 0 => Reply::Retry,
        other => Reply::Fail(other),
    }
}

/// "1.2 GB", "34 MB" or "0 MB".
pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", bytes / 1_000_000)
    }
}

fn explain(fault: &Fault, kept: u64) -> String {
    let again = if kept >= 1_000_000 {
        format!("Try again to continue from {}.", format_size(kept))
    } else {
        "Try again.".to_string()
    };
    match fault {
        Fault::Stalled => format!("The connection stopped sending data. {again}"),
        Fault::Network => format!("The connection stopped. {again}"),
        Fault::Http(code) => format!("The download server answered with an error ({code}). {again}"),
        Fault::Disk => "Yapp could not save the model. Check that there is free disk space, then try again.".to_string(),
        Fault::TooBig => "The downloaded file was larger than expected. Try again.".to_string(),
    }
}

enum Msg {
    /// The file on disk now holds this many bytes.
    Progress(u64),
    Done,
    Fault(Fault),
}

/// Fetches one file into `part`, continuing it when possible. Runs on its own
/// thread so the caller can give up on a read that never returns; `abandon`
/// stops it from touching the file after that.
fn fetch(
    client: reqwest::blocking::Client,
    url: String,
    part: PathBuf,
    size: u64,
    abandon: Arc<AtomicBool>,
    tx: mpsc::Sender<Msg>,
) {
    let send = |m: Msg| !abandon.load(Ordering::Relaxed) && tx.send(m).is_ok();
    let mut retried = false;
    loop {
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let offset = resume_offset(have, size);
        let mut req = client.get(&url);
        if offset > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let mut resp = match req.send() {
            Ok(r) => r,
            Err(_) => {
                send(Msg::Fault(Fault::Network));
                return;
            }
        };
        let append = match classify(resp.status().as_u16(), offset) {
            Reply::Append => true,
            Reply::Restart => false,
            Reply::Retry if !retried => {
                retried = true;
                let _ = std::fs::remove_file(&part);
                continue;
            }
            Reply::Retry => {
                send(Msg::Fault(Fault::Http(416)));
                return;
            }
            Reply::Fail(code) => {
                send(Msg::Fault(Fault::Http(code)));
                return;
            }
        };
        let opened = if append {
            std::fs::OpenOptions::new().append(true).open(&part)
        } else {
            std::fs::File::create(&part)
        };
        let mut file = match opened {
            Ok(f) => f,
            Err(_) => {
                send(Msg::Fault(Fault::Disk));
                return;
            }
        };
        let mut got = if append { offset } else { 0 };
        if !send(Msg::Progress(got)) {
            return;
        }
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = match resp.read(&mut buf) {
                Ok(n) => n,
                Err(_) => {
                    send(Msg::Fault(Fault::Network));
                    return;
                }
            };
            if abandon.load(Ordering::Relaxed) {
                return;
            }
            if n == 0 {
                break;
            }
            if file.write_all(&buf[..n]).is_err() {
                send(Msg::Fault(Fault::Disk));
                return;
            }
            got += n as u64;
            if !send(Msg::Progress(got)) {
                return;
            }
        }
        if file.flush().is_err() {
            send(Msg::Fault(Fault::Disk));
            return;
        }
        drop(file);
        if got > size {
            let _ = std::fs::remove_file(&part);
            send(Msg::Fault(Fault::TooBig));
        } else if got < size {
            // Closed early: keep what arrived so the next try continues it.
            send(Msg::Fault(Fault::Network));
        } else {
            send(Msg::Done);
        }
        return;
    }
}

/// Downloads any missing files of both models, the speech model first.
/// `progress` receives (bytes done, total bytes) across both.
pub fn download(data_dir: &Path, cancel: Arc<AtomicBool>, progress: impl Fn(u64, u64)) -> Result<(), DownloadError> {
    let speech: u64 = FILES.iter().map(|(_, s)| s).sum();
    let total = total_size();
    download_from(BASE_URL, &FILES, &model_dir(data_dir), cancel.clone(), IDLE_TIMEOUT, |done, _| progress(done, total))?;
    download_from(TIDY_URL, &TIDY_FILES, &tidy_dir(data_dir), cancel, IDLE_TIMEOUT, |done, _| progress(speech + done, total))
}

/// One model's files from `base_url` into `dir`, with the idle limit given,
/// so the same code can be run against a local server.
pub fn download_from(
    base_url: &str,
    files: &[(&str, u64)],
    dir: &Path,
    cancel: Arc<AtomicBool>,
    idle: Duration,
    progress: impl Fn(u64, u64),
) -> Result<(), DownloadError> {
    std::fs::create_dir_all(dir).map_err(|_| DownloadError::Failed(explain(&Fault::Disk, 0)))?;
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Yapp/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(idle)
        .timeout(None)
        .build()
        .map_err(|_| DownloadError::Failed(explain(&Fault::Network, 0)))?;
    let total: u64 = files.iter().map(|(_, s)| s).sum();
    let mut done = 0u64;

    for (name, size) in files {
        let size = *size;
        let dest = dir.join(name);
        if std::fs::metadata(&dest).map(|m| m.len() == size).unwrap_or(false) {
            done += size;
            progress(done, total);
            continue;
        }
        let part = dir.join(format!("{name}.part"));
        let abandon = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();
        {
            let (client, url, part, abandon) =
                (client.clone(), format!("{base_url}/{name}"), part.clone(), abandon.clone());
            std::thread::spawn(move || fetch(client, url, part, size, abandon, tx));
        }
        let mut last_heard = Instant::now();
        let mut last_report = 0u64;
        let fault = loop {
            if cancel.load(Ordering::Relaxed) {
                abandon.store(true, Ordering::Relaxed);
                return Err(DownloadError::Cancelled);
            }
            match rx.recv_timeout(POLL) {
                Ok(Msg::Progress(got)) => {
                    last_heard = Instant::now();
                    if got == 0 || got.abs_diff(last_report) >= 2 * 1024 * 1024 {
                        last_report = got;
                        progress(done + got, total);
                    }
                }
                Ok(Msg::Done) => break None,
                Ok(Msg::Fault(f)) => break Some(f),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if last_heard.elapsed() >= idle {
                        abandon.store(true, Ordering::Relaxed);
                        break Some(Fault::Stalled);
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break Some(Fault::Network),
            }
        };
        if let Some(f) = fault {
            let kept = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            return Err(DownloadError::Failed(explain(&f, kept)));
        }
        std::fs::rename(&part, &dest).map_err(|_| DownloadError::Failed(explain(&Fault::Disk, 0)))?;
        done += size;
        progress(done, total);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Downloads the published tidy model through the same code the app uses
    /// and checks it counts as installed. Uses the network, so it runs only
    /// when asked: `cargo test -p yapp --lib -- --ignored tidy_model_downloads`.
    #[test]
    #[ignore]
    fn tidy_model_downloads_from_hugging_face() {
        let data = std::env::temp_dir().join(format!("yapp-tidy-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let done = std::sync::Mutex::new(0u64);
        download_from(TIDY_URL, &TIDY_FILES, &tidy_dir(&data), Arc::new(AtomicBool::new(false)), IDLE_TIMEOUT, |d, _| {
            *done.lock().unwrap() = d
        })
        .expect("download");
        assert!(tidy_installed(&data));
        assert_eq!(*done.lock().unwrap(), tidy_size());
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn resumes_a_shorter_part_and_restarts_otherwise() {
        assert_eq!(resume_offset(3_000_000, 652_183_999), 3_000_000);
        assert_eq!(resume_offset(0, 100), 0);
        assert_eq!(resume_offset(100, 100), 0);
        assert_eq!(resume_offset(101, 100), 0);
    }

    #[test]
    fn only_a_206_continues_the_part_file() {
        assert_eq!(classify(206, 500), Reply::Append);
        assert_eq!(classify(200, 500), Reply::Restart);
        assert_eq!(classify(200, 0), Reply::Restart);
        assert_eq!(classify(416, 500), Reply::Retry);
        assert_eq!(classify(404, 0), Reply::Fail(404));
    }

    #[test]
    fn error_text_names_how_much_is_kept() {
        assert_eq!(
            explain(&Fault::Network, 1_200_000_000),
            "The connection stopped. Try again to continue from 1.2 GB."
        );
        assert_eq!(explain(&Fault::Stalled, 300_000_000), "The connection stopped sending data. Try again to continue from 300 MB.");
        assert_eq!(explain(&Fault::Network, 10), "The connection stopped. Try again.");
    }
}
