//! The tidy model on disk and its updates. Hugging Face holds the current
//! model and a `manifest.json` naming each file with its size and SHA-256.
//! Yapp reads the manifest at start; when it differs from the installed copy,
//! Settings offers Update. A new model therefore needs no Yapp release: upload
//! the files and the manifest.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::models::{download_from, DownloadError, IDLE_TIMEOUT};

/// Where the tidy model and its manifest are downloaded from.
pub const URL: &str = "https://huggingface.co/struan-assembly/yapp-tidy/resolve/main";

const MANIFEST: &str = "manifest.json";

/// Folders Yapp 0.14.0 and 0.15.0 installed the tidy model into, moved to
/// [`dir`] on first start.
const LEGACY_DIRS: [&str; 1] = ["yapp-tidy-v1"];

/// The files Yapp loads. A manifest must name all of them.
const NEEDED: [&str; 3] = ["tagger.onnx", "tokenizer.json", "config.json"];

/// Shown before the manifest has been read, so the first download can say
/// how big it is. The size of the model published with this code.
pub const SIZE_HINT: u64 = 164_422_987 + 3_583_228 + 2_671;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub files: Vec<File>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

impl Manifest {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Rejects a manifest that misses a needed file or names a path.
    fn check(&self) -> Result<()> {
        for need in NEEDED {
            if !self.files.iter().any(|f| f.name == need) {
                bail!("manifest has no {need}");
            }
        }
        if self.files.iter().any(|f| f.name.contains(['/', '\\']) || f.name.starts_with('.')) {
            bail!("manifest names a path");
        }
        Ok(())
    }
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("tidy")
}

/// Moves a tidy model installed by Yapp 0.14.0 or 0.15.0 to [`dir`].
pub fn migrate(data_dir: &Path) {
    let to = dir(data_dir);
    if to.exists() {
        return;
    }
    for old in LEGACY_DIRS {
        let from = data_dir.join("models").join(old);
        if NEEDED.iter().all(|f| from.join(f).is_file()) {
            if let Err(e) = std::fs::rename(&from, &to) {
                log::warn!("couldn't move the tidy model to {}: {e}", to.display());
            }
            return;
        }
    }
}

/// Whether a tidy model is installed: every needed file present, and the
/// sizes the installed manifest lists, when there is one.
pub fn installed(data_dir: &Path) -> bool {
    let d = dir(data_dir);
    if !NEEDED.iter().all(|f| d.join(f).is_file()) {
        return false;
    }
    match local(data_dir) {
        Some(m) => m.files.iter().all(|f| std::fs::metadata(d.join(&f.name)).map(|x| x.len() == f.size).unwrap_or(false)),
        None => true,
    }
}

/// The manifest of the installed model, written after each download.
pub fn local(data_dir: &Path) -> Option<Manifest> {
    let text = std::fs::read_to_string(dir(data_dir).join(MANIFEST)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Reads the current manifest from Hugging Face.
pub fn fetch() -> Result<Manifest> {
    let client = reqwest::blocking::Client::builder()
        .user_agent(concat!("Yapp/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .build()?;
    let body = client.get(format!("{URL}/{MANIFEST}")).send()?.error_for_status()?.bytes()?;
    let m: Manifest = serde_json::from_slice(&body)?;
    m.check()?;
    Ok(m)
}

/// Whether the installed model is the one `remote` describes. A model with
/// no installed manifest (from Yapp 0.14.0 or 0.15.0) is hashed once; when it
/// matches, its manifest is written so it isn't hashed again.
pub fn current(data_dir: &Path, remote: &Manifest) -> bool {
    if let Some(m) = local(data_dir) {
        return &m == remote;
    }
    let d = dir(data_dir);
    let same = remote.files.iter().all(|f| sha256(&d.join(&f.name)).is_ok_and(|h| h == f.sha256));
    if same {
        let _ = write_manifest(&d, remote);
    }
    same
}

fn write_manifest(d: &Path, m: &Manifest) -> Result<()> {
    std::fs::write(d.join(MANIFEST), serde_json::to_vec_pretty(m)?)?;
    Ok(())
}

pub fn sha256(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn next_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("tidy.next")
}

/// Marks a staged model whose every file passed its hash check.
const READY: &str = "ready";

/// Downloads the model `remote` describes into a staging folder and checks
/// every file's hash. A part left by an earlier attempt resumes only when it
/// was for this same model. Call [`install`] next.
pub fn download(
    data_dir: &Path,
    remote: &Manifest,
    cancel: Arc<AtomicBool>,
    progress: impl Fn(u64, u64),
) -> Result<(), DownloadError> {
    let fail = |m: &str| DownloadError::Failed(m.to_string());
    let next = next_dir(data_dir);
    let staged: Option<Manifest> =
        std::fs::read_to_string(next.join(MANIFEST)).ok().and_then(|t| serde_json::from_str(&t).ok());
    if staged.as_ref() != Some(remote) {
        let _ = std::fs::remove_dir_all(&next);
    }
    std::fs::create_dir_all(&next).map_err(|_| fail("Couldn't save the tidy model."))?;
    let _ = std::fs::remove_file(next.join(READY));
    write_manifest(&next, remote).map_err(|_| fail("Couldn't save the tidy model."))?;
    let files: Vec<(&str, u64)> = remote.files.iter().map(|f| (f.name.as_str(), f.size)).collect();
    download_from(URL, &files, &next, cancel, IDLE_TIMEOUT, progress)?;
    for f in &remote.files {
        if sha256(&next.join(&f.name)).ok().as_deref() != Some(f.sha256.as_str()) {
            let _ = std::fs::remove_dir_all(&next);
            return Err(fail("The tidy model download was damaged. Try again."));
        }
    }
    std::fs::write(next.join(READY), b"").map_err(|_| fail("Couldn't save the tidy model."))?;
    Ok(())
}

/// Swaps a downloaded, checked model in for the installed one. The caller
/// must have released the loaded model, whose files may otherwise be in use.
pub fn install(data_dir: &Path) -> Result<()> {
    let next = next_dir(data_dir);
    if !next.join(READY).is_file() {
        bail!("no checked tidy model to install");
    }
    swap(&next, &dir(data_dir))?;
    let _ = std::fs::remove_file(dir(data_dir).join(READY));
    Ok(())
}

/// Installs a model that was downloaded and checked but couldn't be swapped
/// in, for example because Windows still had a file open. Runs at start,
/// before anything loads the model.
pub fn finish_pending(data_dir: &Path) {
    if next_dir(data_dir).join(READY).is_file() {
        match install(data_dir) {
            Ok(()) => log::info!("tidy: installed the model downloaded last time"),
            Err(e) => log::warn!("tidy: couldn't install the downloaded model: {e:#}"),
        }
    }
}

/// Puts `next` in place of `current`, keeping `current` until `next` is in.
fn swap(next: &Path, current: &Path) -> Result<()> {
    let old = current.with_extension("old");
    let _ = std::fs::remove_dir_all(&old);
    if current.exists() {
        std::fs::rename(current, &old).context("moving the installed model aside")?;
    }
    if let Err(e) = std::fs::rename(next, current) {
        let _ = std::fs::rename(&old, current);
        return Err(e).context("moving the new model in");
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("yapp-tidy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn manifest_for(d: &Path) -> Manifest {
        Manifest {
            files: NEEDED
                .iter()
                .map(|n| File {
                    name: n.to_string(),
                    size: std::fs::metadata(d.join(n)).unwrap().len(),
                    sha256: sha256(&d.join(n)).unwrap(),
                })
                .collect(),
        }
    }

    fn install(data: &Path, folder: &str, text: &str) {
        let d = data.join("models").join(folder);
        std::fs::create_dir_all(&d).unwrap();
        for n in NEEDED {
            std::fs::write(d.join(n), format!("{n} {text}")).unwrap();
        }
    }

    #[test]
    fn hashes_a_file() {
        let d = temp("hash");
        std::fs::write(d.join("a"), "abc").unwrap();
        assert_eq!(sha256(&d.join("a")).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_old_install_moves_and_is_matched_by_hash_once() {
        let data = temp("migrate");
        install(&data, "yapp-tidy-v1", "one");
        migrate(&data);
        assert!(installed(&data));
        let remote = manifest_for(&dir(&data));
        assert!(local(&data).is_none());
        assert!(current(&data, &remote));
        assert_eq!(local(&data).as_ref(), Some(&remote));

        // A new model upstream: same names, different contents.
        let mut newer = remote.clone();
        newer.files[0].sha256 = "0".repeat(64);
        assert!(!current(&data, &newer));
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn swap_replaces_the_installed_model() {
        let data = temp("swap");
        install(&data, "tidy", "old");
        install(&data, "tidy.next", "new");
        swap(&data.join("models/tidy.next"), &dir(&data)).unwrap();
        assert_eq!(std::fs::read_to_string(dir(&data).join("config.json")).unwrap(), "config.json new");
        assert!(!data.join("models/tidy.next").exists());
        assert!(!data.join("models/tidy.old").exists());
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn only_a_checked_download_installs() {
        let data = temp("pending");
        install(&data, "tidy", "old");
        install(&data, "tidy.next", "new");
        assert!(super::install(&data).is_err());
        finish_pending(&data);
        assert_eq!(std::fs::read_to_string(dir(&data).join("config.json")).unwrap(), "config.json old");
        std::fs::write(next_dir(&data).join(READY), b"").unwrap();
        finish_pending(&data);
        assert_eq!(std::fs::read_to_string(dir(&data).join("config.json")).unwrap(), "config.json new");
        assert!(!dir(&data).join(READY).exists());
        let _ = std::fs::remove_dir_all(data);
    }

    #[test]
    fn rejects_a_manifest_missing_a_file_or_naming_a_path() {
        let ok = |name: &str| File { name: name.into(), size: 1, sha256: String::new() };
        let mut m = Manifest { files: NEEDED.iter().map(|n| ok(n)).collect() };
        assert!(m.check().is_ok());
        m.files.push(ok("../evil"));
        assert!(m.check().is_err());
        m.files.truncate(2);
        assert!(m.check().is_err());
    }

    /// Reads the published manifest and downloads the model through the
    /// app's own code. Uses the network, so it runs only when asked:
    /// `cargo test -p yapp --lib -- --ignored published_tidy_model`.
    #[test]
    #[ignore]
    fn published_tidy_model_downloads_and_matches_its_manifest() {
        let data = temp("published");
        let remote = fetch().expect("manifest");
        download(&data, &remote, Arc::new(AtomicBool::new(false)), |_, _| {}).expect("download");
        super::install(&data).expect("install");
        assert!(installed(&data));
        assert!(current(&data, &remote));
        let _ = std::fs::remove_dir_all(data);
    }
}
