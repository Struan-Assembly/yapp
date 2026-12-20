//! The linked project folders' index, kept in memory and scanned in the
//! background so a dictation never waits for it. Names are never logged or
//! saved: only counts and timings reach the log.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;
use yapp_core::project::{self, Index};

use crate::settings::ProjectFolder;

/// A scan older than this is repeated at the next dictation start, whatever
/// the folder's timestamps say (a deep edit does not move them). Chosen, not
/// measured.
const REFRESH: Duration = Duration::from_secs(5 * 60);

/// What the Settings list shows for one linked folder.
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub path: String,
    pub files: usize,
    pub symbols: usize,
    pub missing: bool,
    pub scanning: bool,
}

/// Rows with a repeated path (ignoring a trailing separator) dropped, the
/// first kept, and empty paths removed.
pub fn dedupe(rows: &[ProjectFolder]) -> Vec<ProjectFolder> {
    let mut out: Vec<ProjectFolder> = Vec::new();
    for r in rows {
        let key = normal(&r.path);
        if !key.is_empty() && !out.iter().any(|o| same(&normal(&o.path), &key)) {
            out.push(ProjectFolder { path: r.path.clone(), enabled: r.enabled });
        }
    }
    out
}

fn normal(path: &str) -> String {
    let t = path.trim().trim_end_matches(['/', '\\']);
    if t.is_empty() && path.trim().starts_with(['/', '\\']) { "/".into() } else { t.to_string() }
}

/// Windows paths are not case sensitive.
fn same(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// Indexes the enabled folders that exist, merged into one, with a summary
/// per row in the order given. Disabled and missing folders are not read.
pub fn combine(
    rows: &[ProjectFolder],
    exists: impl Fn(&Path) -> bool,
    scan: impl Fn(&Path) -> Index,
) -> (Index, Vec<Summary>) {
    let mut all = Index::default();
    let mut summaries = Vec::new();
    for r in dedupe(rows) {
        let mut s = Summary { path: r.path.clone(), ..Summary::default() };
        let path = PathBuf::from(&r.path);
        if !exists(&path) {
            s.missing = true;
        } else if r.enabled {
            let index = scan(&path);
            s.files = index.file_count();
            s.symbols = index.ident_count();
            all.merge(index);
        }
        summaries.push(s);
    }
    (all, summaries)
}

/// Timestamps of a folder and its git metadata: cheap to read, and they move
/// when files are added or a branch changes.
fn stamp(path: &str) -> Vec<Option<SystemTime>> {
    let root = Path::new(path);
    [root.to_path_buf(), root.join(".git"), root.join(".git").join("index")]
        .iter()
        .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
        .collect()
}

#[derive(Default)]
struct State {
    rows: Vec<ProjectFolder>,
    index: Arc<Index>,
    /// Whether `index` came from at least one enabled folder.
    active: bool,
    summaries: Vec<Summary>,
    scanning: bool,
    /// Bumped when the rows change, so a scan of old rows is dropped.
    generation: u64,
    scanned: Option<(Instant, Vec<(String, Vec<Option<SystemTime>>)>)>,
}

#[derive(Default)]
pub struct Manager {
    state: Mutex<State>,
}

pub type Notify = Arc<dyn Fn() + Send + Sync>;

impl Manager {
    /// Replaces the linked folders and scans them in the background.
    pub fn set_folders(self: &Arc<Self>, rows: &[ProjectFolder], notify: Notify) {
        let rows = dedupe(rows);
        {
            let mut s = self.state.lock().unwrap();
            if s.rows == rows && (s.scanned.is_some() || s.scanning) {
                return;
            }
            s.rows = rows;
            s.generation += 1;
            s.scanned = None;
        }
        self.scan_in_background(notify);
    }

    /// Scans again when a folder's timestamps moved or the last scan is old.
    /// Cheap and never blocks: the scan runs on its own thread.
    pub fn refresh_if_stale(self: &Arc<Self>, notify: Notify) {
        let due = {
            let s = self.state.lock().unwrap();
            if s.scanning || s.rows.iter().all(|r| !r.enabled) {
                false
            } else {
                match &s.scanned {
                    None => true,
                    Some((at, stamps)) => {
                        at.elapsed() > REFRESH || s.rows.iter().filter(|r| r.enabled).any(|r| {
                            stamps.iter().find(|(p, _)| *p == r.path).map(|(_, st)| *st != stamp(&r.path)).unwrap_or(true)
                        })
                    }
                }
            }
        };
        if due {
            self.scan_in_background(notify);
        }
    }

    fn scan_in_background(self: &Arc<Self>, notify: Notify) {
        let (rows, generation) = {
            let mut s = self.state.lock().unwrap();
            if s.scanning {
                // The running scan sees the new rows when it ends.
                return;
            }
            s.scanning = true;
            (s.rows.clone(), s.generation)
        };
        notify();
        let this = self.clone();
        std::thread::spawn(move || {
            let started = Instant::now();
            let stamps: Vec<_> = rows.iter().map(|r| (r.path.clone(), stamp(&r.path))).collect();
            let (index, summaries) = combine(&rows, |p| p.is_dir(), project::scan);
            let again = {
                let mut s = this.state.lock().unwrap();
                s.scanning = false;
                if s.generation == generation {
                    log::info!(
                        "projects: indexed {} folders, {} files, {} names in {}",
                        summaries.iter().filter(|x| !x.missing).count(),
                        index.file_count(),
                        index.ident_count(),
                        yapp_core::pipeline::ms(started.elapsed()),
                    );
                    s.active = rows.iter().zip(&summaries).any(|(r, x)| r.enabled && !x.missing);
                    s.index = Arc::new(index);
                    s.summaries = summaries;
                    s.scanned = Some((Instant::now(), stamps));
                    false
                } else {
                    // The rows changed while scanning: scan the new ones.
                    true
                }
            };
            notify();
            if again {
                this.scan_in_background(notify);
            }
        });
    }

    /// The combined index, or None while no enabled folder has been read.
    pub fn index(&self) -> Option<Arc<Index>> {
        let s = self.state.lock().unwrap();
        s.active.then(|| s.index.clone())
    }

    /// One summary per linked folder, in order. A folder not read yet is
    /// shown as scanning.
    pub fn status(&self) -> Vec<Summary> {
        let s = self.state.lock().unwrap();
        s.rows
            .iter()
            .map(|r| match s.summaries.iter().find(|x| x.path == r.path) {
                Some(x) if s.scanned.is_some() => x.clone(),
                _ => Summary { path: r.path.clone(), scanning: r.enabled, ..Summary::default() },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, enabled: bool) -> ProjectFolder {
        ProjectFolder { path: path.into(), enabled }
    }

    fn folder(tag: &str, file: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("yapp-projects-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(file), "fn spawn_background() {}\n").unwrap();
        root
    }

    #[test]
    fn a_folder_linked_twice_is_kept_once() {
        let rows = [row("/a/b", true), row("/a/b/", false), row("/c", true), row("  ", true)];
        assert_eq!(dedupe(&rows), [row("/a/b", true), row("/c", true)]);
    }

    #[test]
    fn only_enabled_folders_that_exist_are_indexed() {
        let on = folder("on", "frobnicator.rs");
        let off = folder("off", "quibbleton.rs");
        let gone = std::env::temp_dir().join("yapp-projects-never-there");
        let rows = [
            row(on.to_str().unwrap(), true),
            row(off.to_str().unwrap(), false),
            row(gone.to_str().unwrap(), true),
        ];
        let (index, summaries) = combine(&rows, |p| p.is_dir(), project::scan);
        std::fs::remove_dir_all(&on).unwrap();
        std::fs::remove_dir_all(&off).unwrap();
        assert!(summaries[0].files >= 1 && !summaries[0].missing);
        assert_eq!((summaries[1].files, summaries[1].missing), (0, false));
        assert!(summaries[2].missing);
        let words = index.steering_phrases(30).join(" ");
        assert!(words.contains("frobnicator") && !words.contains("quibbleton"));
    }

    #[test]
    fn steering_puts_vocabulary_first_then_copied_then_the_project() {
        let root = folder("steer", "frobnicator.rs");
        let (index, _) = combine(&[row(root.to_str().unwrap(), true)], |p| p.is_dir(), project::scan);
        std::fs::remove_dir_all(&root).unwrap();
        let rules = [yapp_core::vocab::Rule { heard: "x".into(), written: "Zorp".into() }];
        let copied = vec!["Quux".to_string(), "Zorp".to_string()];
        let phrases = yapp_core::pipeline::steering(&rules, &copied, Some(&index));
        assert_eq!(&phrases[..2], ["Zorp", "Quux"]);
        assert_eq!(phrases.iter().filter(|p| *p == "Zorp").count(), 1);
        assert!(phrases.iter().skip(2).any(|p| p.eq_ignore_ascii_case("frobnicator")));
    }
}
