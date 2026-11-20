//! The test lab in the app: clips saved when Save recordings is on, listed in
//! Settings, marked with what was really said, and run again to score them.
//! The clip format lives in `yapp_core::lab`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use serde::Serialize;
use yapp_core::lab::{self, ClipInfo};

/// A clip for the Test lab page.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: String,
    #[serde(flatten)]
    pub info: ClipInfo,
    /// Words wrong and words said, once the clip is marked.
    pub errors: Option<usize>,
    pub words: Option<usize>,
}

impl Clip {
    fn new(id: String, info: ClipInfo) -> Self {
        let score = info.score();
        Self { id, info, errors: score.map(|s| s.0), words: score.map(|s| s.1) }
    }
}

/// One clip run again with the current settings.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Rerun {
    pub id: String,
    pub output: Option<String>,
    pub errors: usize,
    pub words: usize,
}

pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("test-lab")
}

/// A clip's folder. Ids are the folder names Yapp makes, digits only, so a
/// request can't reach outside the lab.
pub fn dir(data_dir: &Path, id: &str) -> Result<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        bail!("no such clip");
    }
    let dir = root(data_dir).join(id);
    if !dir.is_dir() {
        bail!("no such clip");
    }
    Ok(dir)
}

pub fn list(data_dir: &Path) -> Vec<Clip> {
    lab::list(&root(data_dir)).into_iter().map(|(id, info)| Clip::new(id, info)).collect()
}

/// Marks what was really said. None unmarks; empty means nobody spoke.
pub fn set_expected(data_dir: &Path, id: &str, expected: Option<String>) -> Result<Clip> {
    let dir = dir(data_dir, id)?;
    let mut info = lab::load(&dir)?;
    info.expected = expected.map(|e| e.trim().to_string());
    lab::save(&dir, &info)?;
    Ok(Clip::new(id.to_string(), info))
}

pub fn delete(data_dir: &Path, id: &str) -> Result<()> {
    std::fs::remove_dir_all(dir(data_dir, id)?)?;
    Ok(())
}

pub fn delete_all(data_dir: &Path) -> Result<()> {
    let root = root(data_dir);
    if root.exists() {
        std::fs::remove_dir_all(root)?;
    }
    Ok(())
}

/// Opens the lab folder in Explorer or Finder.
pub fn open_folder(data_dir: &Path) -> Result<()> {
    let root = root(data_dir);
    std::fs::create_dir_all(&root)?;
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program).arg(&root).spawn()?;
    Ok(())
}
