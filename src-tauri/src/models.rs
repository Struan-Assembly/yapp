//! Downloads the speech model into the app data directory.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{bail, Context, Result};

/// Folder name for the installed model.
pub const MODEL_ID: &str = "parakeet-tdt-0.6b-v3-int8";

/// Where model files are downloaded from.
/// TODO: switch to Yapp's own Hugging Face repo once it exists.
pub const BASE_URL: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main";

/// Each file and its exact size in bytes.
pub const FILES: [(&str, u64); 4] = [
    ("nemo128.onnx", 139_764),
    ("encoder-model.int8.onnx", 652_183_999),
    ("decoder_joint-model.int8.onnx", 18_202_004),
    ("vocab.txt", 93_939),
];

pub fn total_size() -> u64 {
    FILES.iter().map(|(_, s)| s).sum()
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

/// Downloads any missing files. `progress` receives (bytes done, total bytes).
pub fn download(data_dir: &Path, cancel: Arc<AtomicBool>, progress: impl Fn(u64, u64)) -> Result<()> {
    let dir = model_dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Yapp/", env!("CARGO_PKG_VERSION")))
        .timeout(None)
        .build()?;
    let total = total_size();
    let mut done = 0u64;

    for (name, size) in FILES {
        let dest = dir.join(name);
        if std::fs::metadata(&dest).map(|m| m.len() == size).unwrap_or(false) {
            done += size;
            progress(done, total);
            continue;
        }
        let part = dir.join(format!("{name}.part"));
        let mut resp = client
            .get(format!("{BASE_URL}/{name}"))
            .send()
            .and_then(|r| r.error_for_status())
            .with_context(|| format!("downloading {name}"))?;
        let mut file = std::fs::File::create(&part)?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut got = 0u64;
        let mut last_report = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = std::fs::remove_file(&part);
                bail!("download cancelled");
            }
            let n = resp.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            got += n as u64;
            if got - last_report >= 2 * 1024 * 1024 {
                last_report = got;
                progress(done + got, total);
            }
        }
        file.flush()?;
        drop(file);
        if got != size {
            let _ = std::fs::remove_file(&part);
            bail!("{name} is {got} bytes, expected {size}");
        }
        std::fs::rename(&part, &dest)?;
        done += size;
        progress(done, total);
    }
    Ok(())
}
