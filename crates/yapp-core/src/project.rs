//! Project context: file names and code names from a folder the user linked,
//! so dictating about code writes `controller.rs` and `transcribe_timed`
//! instead of "controller dot rs" and "transcribe timed".
//!
//! [`scan`] walks the folder in plain Rust (no other programs), skipping
//! hidden, build and vendor folders and what the top `.gitignore` lists.
//! [`Index::steering_phrases`] gives a few uncommon words to steer the decoder
//! toward ([`crate::bias`]); [`apply`] rewrites spoken file and code names
//! after transcription, only where exactly one real name fits.
//!
//! Kept in memory only: no index is written down, and no name is logged.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

use crate::copied::common;

/// Deepest folder level walked below the linked folder.
pub const MAX_DEPTH: usize = 8;
/// Most files taken from one folder.
pub const MAX_FILES: usize = 5_000;
/// Most source files read for code names, newest first.
pub const MAX_SOURCES: usize = 200;
/// Larger source files are generated or data, and are not read.
pub const MAX_SOURCE_BYTES: u64 = 128 * 1024;
/// Steering phrases given by default, like [`crate::copied::MAX_PHRASES`]:
/// every extra phrase is a chance to write a listed word over a said one.
pub const STEERING: usize = 30;
/// Most code names kept from one folder.
const MAX_IDENTS: usize = 20_000;
/// Most words a spoken file or code name may take.
const MAX_SPAN: usize = 12;

/// Build output, dependencies and tool caches: never the user's own code.
const SKIP_DIRS: [&str; 8] = ["node_modules", "target", "dist", "build", "vendor", "__pycache__", ".next", ".venv"];

/// Files read for code names.
const SOURCE_EXTS: [&str; 32] = [
    "rs", "ts", "tsx", "js", "jsx", "mjs", "py", "go", "java", "kt", "swift", "c", "h", "cc", "cpp", "hpp", "cs", "rb",
    "php", "toml", "json", "yaml", "yml", "md", "css", "scss", "html", "sh", "ps1", "sql", "vue", "svelte",
];

/// Words every codebase is full of, which steering would only force on
/// ordinary speech.
const GENERIC: [&str; 40] = [
    "impl", "func", "async", "await", "const", "enum", "struct", "self", "args", "bool", "usize", "isize", "string",
    "println", "todo", "init", "util", "utils", "temp", "tmp", "data", "info", "test", "tests", "spec", "main", "index",
    "config", "default", "value", "values", "item", "items", "result", "error", "errors", "option", "some", "none",
    "null",
];

/// A name with the time its file last changed, for ranking.
#[derive(Clone, Debug)]
struct Named {
    name: String,
    modified: SystemTime,
}

/// File and code names from linked folders, newest first.
#[derive(Clone, Debug, Default)]
pub struct Index {
    files: Vec<Named>,
    dirs: Vec<Named>,
    idents: Vec<Named>,
    /// Spoken key ("tauri.conf.json", "filejob.rs") to file names.
    file_keys: HashMap<String, Vec<String>>,
    /// Lowercase snake_case name to the names written that way.
    snake: HashMap<String, Vec<String>>,
    /// Lowercase parts joined by spaces ("transcribe timed") to names.
    spoken: HashMap<String, Vec<String>>,
}

/// The name the goal and callers use for [`Index`].
pub type ProjectIndex = Index;

impl Index {
    /// Adds another folder's names, as when the user links several.
    pub fn merge(&mut self, other: Index) {
        self.files.extend(other.files);
        self.dirs.extend(other.dirs);
        self.idents.extend(other.idents);
        self.build();
    }

    /// Number of file names, for a log line (never the names).
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Number of code names, for a log line (never the names).
    pub fn ident_count(&self) -> usize {
        self.idents.len()
    }

    /// Sorts newest first, drops repeats and fills the lookup maps.
    fn build(&mut self) {
        for list in [&mut self.files, &mut self.dirs, &mut self.idents] {
            list.sort_by(|a, b| b.modified.cmp(&a.modified));
            let mut seen = HashSet::new();
            list.retain(|n| seen.insert(n.name.clone()));
        }
        self.idents.truncate(MAX_IDENTS);
        self.file_keys.clear();
        self.snake.clear();
        self.spoken.clear();
        for f in &self.files {
            if let Some(key) = file_key(&f.name) {
                push_unique(self.file_keys.entry(key).or_default(), &f.name);
            }
        }
        let stems = self.files.iter().filter_map(|f| f.name.split('.').next());
        let names: Vec<String> = self
            .idents
            .iter()
            .map(|n| n.name.as_str())
            .chain(self.dirs.iter().map(|d| d.name.as_str()))
            .chain(stems)
            .filter(|n| identifier(n))
            .map(str::to_string)
            .collect();
        for name in names {
            if name.contains('_') {
                push_unique(self.snake.entry(name.to_lowercase()).or_default(), &name);
            }
            push_unique(self.spoken.entry(parts(&name).join(" ")).or_default(), &name);
        }
    }

    /// Up to `max` uncommon words from the most recently edited file and
    /// folder names, then code names, to
    /// steer the decoder toward: never a common English word, a short one or
    /// one every codebase uses, so ordinary speech keeps its words.
    pub fn steering_phrases(&self, max: usize) -> Vec<String> {
        let stems = self.files.iter().map(|f| Named { name: f.name.split('.').next().unwrap_or("").to_string(), ..*f });
        // The project's own file and folder names first: code names are full
        // of library calls ("unwrap", "lowercase") that say little.
        let mut all: Vec<Named> = stems.chain(self.dirs.iter().cloned()).collect();
        all.sort_by(|a, b| b.modified.cmp(&a.modified));
        all.extend(self.idents.iter().cloned());
        let mut out: Vec<String> = Vec::new();
        for n in all {
            for part in parts(&n.name) {
                if out.len() >= max {
                    return out;
                }
                let steer = part.chars().count() >= 4
                    && part.chars().all(|c| c.is_ascii_alphabetic())
                    && !common(&part)
                    && !GENERIC.contains(&part.as_str())
                    && !out.contains(&part);
                if steer {
                    out.push(part);
                }
            }
        }
        out
    }
}

fn push_unique(list: &mut Vec<String>, name: &str) {
    if !list.iter().any(|n| n == name) {
        list.push(name.to_string());
    }
}

/// A file name as it would be spoken: lowercase, letters and digits only in
/// each dot-separated part. "file_job.rs" is "filejob.rs". None without an
/// extension.
fn file_key(name: &str) -> Option<String> {
    let segs: Vec<String> =
        name.split('.').map(|s| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()).collect();
    (segs.len() >= 2 && segs.iter().all(|s| !s.is_empty())).then(|| segs.join("."))
}

/// The lowercase words of a code name: "StatePayload" is "state payload",
/// "key_after" is "key after", "HTTPServer" is "http server".
fn parts(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in name.split(['_', '-']).filter(|p| !p.is_empty()) {
        let chars: Vec<char> = piece.chars().collect();
        let mut word = String::new();
        for (i, &c) in chars.iter().enumerate() {
            let prev = i.checked_sub(1).map(|j| chars[j]);
            let next = chars.get(i + 1).copied();
            let hump = c.is_uppercase()
                && (prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit())
                    || (prev.is_some_and(char::is_uppercase) && next.is_some_and(char::is_lowercase)));
            if hump && !word.is_empty() {
                out.push(std::mem::take(&mut word).to_lowercase());
            }
            word.push(c);
        }
        if !word.is_empty() {
            out.push(word.to_lowercase());
        }
    }
    out
}

/// A code name made of several words: snake_case, kebab-case, camelCase or
/// PascalCase, 4 to 48 chars, not itself a common word ("JavaScript").
fn identifier(name: &str) -> bool {
    let n = name.chars().count();
    if !(4..=48).contains(&n)
        || !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !name.ends_with(|c: char| c.is_ascii_alphanumeric())
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        || (name.contains('_') && name.contains('-'))
    {
        return false;
    }
    let ps = parts(name);
    if ps.len() < 2 || common(&ps.concat()) {
        return false;
    }
    if name.contains('-') {
        // "a-b" in code is mostly arithmetic: kebab names are lowercase words.
        return name.split('-').all(|p| p.len() >= 2 && p.starts_with(|c: char| c.is_ascii_lowercase()))
            && !name.chars().any(|c| c.is_uppercase());
    }
    name.split('_').all(|p| !p.is_empty())
}

/// Ignore rules from a folder's top `.gitignore`: `*` and `?` within a path
/// part, `**` across parts, a trailing `/` for folders only, a leading or
/// inner `/` to anchor at the top. Negations are not followed.
struct Ignore(Vec<(String, bool, bool)>);

impl Ignore {
    fn read(root: &Path) -> Self {
        let text = fs::read_to_string(root.join(".gitignore")).unwrap_or_default();
        let mut rules = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let dir_only = line.ends_with('/');
            let p = line.trim_end_matches('/');
            let anchored = p.contains('/');
            rules.push((p.trim_start_matches('/').to_string(), dir_only, anchored));
        }
        Ignore(rules)
    }

    /// `rel` is the path below the root with `/` between parts.
    fn ignores(&self, rel: &str, is_dir: bool) -> bool {
        let base = rel.rsplit('/').next().unwrap_or(rel);
        self.0.iter().any(|(p, dir_only, anchored)| {
            (!dir_only || is_dir) && glob(p.as_bytes(), if *anchored { rel } else { base }.as_bytes())
        })
    }
}

fn glob(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') if p.get(1) == Some(&b'*') => {
            let rest = p[2..].strip_prefix(b"/").unwrap_or(&p[2..]);
            (0..=s.len()).any(|i| glob(rest, &s[i..]))
        }
        Some(b'*') => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != b'/').any(|i| glob(&p[1..], &s[i..])),
        Some(b'?') => s.first().is_some_and(|&c| c != b'/') && glob(&p[1..], &s[1..]),
        Some(c) => s.first() == Some(c) && glob(&p[1..], &s[1..]),
    }
}

/// Walks `root` for file names, folder names and code names, within
/// [`MAX_DEPTH`] and [`MAX_FILES`]. An unreadable folder gives an empty index.
pub fn scan(root: &Path) -> Index {
    let ignore = Ignore::read(root);
    let mut index = Index::default();
    let mut sources: Vec<(std::path::PathBuf, SystemTime)> = Vec::new();
    let mtime = |m: &fs::Metadata| m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    if let (Some(name), Ok(meta)) = (root.file_name().and_then(|n| n.to_str()), fs::metadata(root)) {
        index.dirs.push(Named { name: name.to_string(), modified: mtime(&meta) });
    }
    let mut stack = vec![(root.to_path_buf(), String::new(), 0usize)];
    'walk: while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else { continue };
            // Not followed: a link can leave the folder or loop.
            let Ok(meta) = entry.metadata() else { continue };
            if meta.file_type().is_symlink() || name.starts_with('.') {
                continue;
            }
            let path = if rel.is_empty() { name.clone() } else { format!("{rel}/{name}") };
            if ignore.ignores(&path, meta.is_dir()) {
                continue;
            }
            if meta.is_dir() {
                if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) {
                    index.dirs.push(Named { name: name.clone(), modified: mtime(&meta) });
                    stack.push((entry.path(), path, depth + 1));
                }
            } else if meta.is_file() {
                let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
                if ext.as_deref().is_some_and(|e| SOURCE_EXTS.contains(&e)) && meta.len() <= MAX_SOURCE_BYTES {
                    sources.push((entry.path(), mtime(&meta)));
                }
                index.files.push(Named { name, modified: mtime(&meta) });
                if index.files.len() >= MAX_FILES {
                    break 'walk;
                }
            }
        }
    }
    sources.sort_by(|a, b| b.1.cmp(&a.1));
    for (path, modified) in sources.into_iter().take(MAX_SOURCES) {
        let Ok(bytes) = fs::read(&path) else { continue };
        let text = String::from_utf8_lossy(&bytes);
        let mut seen = HashSet::new();
        for word in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
            let word = word.trim_matches(['_', '-']);
            if identifier(word) && seen.insert(word) {
                index.idents.push(Named { name: word.to_string(), modified });
            }
        }
        if index.idents.len() >= MAX_IDENTS * 4 {
            break;
        }
    }
    index.build();
    index
}

/// One whitespace-separated piece of the text: its byte range and the range
/// of its letters and digits, without leading and trailing punctuation.
#[derive(Clone, Copy)]
struct Chunk {
    start: usize,
    end: usize,
    core_start: usize,
    core_end: usize,
}

impl Chunk {
    fn core<'a>(&self, text: &'a str) -> &'a str {
        &text[self.core_start..self.core_end]
    }
    fn lead<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start..self.core_start]
    }
    fn trail<'a>(&self, text: &'a str) -> &'a str {
        &text[self.core_end..self.end]
    }
    /// A spoken word: letters and digits only. URLs, paths and names already
    /// written as code ("controller.rs", "key_after") are not.
    fn word(&self, text: &str) -> bool {
        let core = self.core(text);
        !core.is_empty() && core.chars().all(char::is_alphanumeric)
    }
    /// A word with no punctuation on either side, as a word inside a name must be.
    fn bare(&self, text: &str) -> bool {
        self.word(text) && self.core_start == self.start && self.core_end == self.end
    }
}

fn chunks(text: &str) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut pos = 0;
    for piece in text.split_whitespace() {
        let start = pos + text[pos..].find(piece).unwrap_or(0);
        let end = start + piece.len();
        pos = end;
        let core_start = piece.find(|c: char| c.is_alphanumeric()).map_or(end, |i| start + i);
        let core_end = piece
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_alphanumeric())
            .map_or(core_start, |(i, c)| start + i + c.len_utf8())
            .max(core_start);
        out.push(Chunk { start, end, core_start, core_end });
    }
    out
}

/// Which chunks a heard form covers, word for word, ignoring case and
/// punctuation.
fn protected<S: AsRef<str>>(text: &str, cs: &[Chunk], heard: &[S]) -> Vec<bool> {
    let words: Vec<String> = cs.iter().map(|c| c.core(text).to_lowercase()).collect();
    let mut kept = vec![false; cs.len()];
    for h in heard {
        let want: Vec<String> = chunks(h.as_ref()).iter().map(|c| c.core(h.as_ref()).to_lowercase()).collect();
        if want.is_empty() || want.len() > words.len() {
            continue;
        }
        for start in 0..=words.len() - want.len() {
            if words[start..start + want.len()] == want[..] {
                kept[start..start + want.len()].iter_mut().for_each(|k| *k = true);
            }
        }
    }
    kept
}

/// The one name `list` holds, if it holds exactly one.
fn only(list: Option<&Vec<String>>) -> Option<&str> {
    match list {
        Some(l) if l.len() == 1 => Some(&l[0]),
        _ => None,
    }
}

/// Rewrites spoken file and code names into the names in `index`:
/// "controller dot rs" to "controller.rs", "app dot t s x" to "App.tsx",
/// "key underscore after" to "key_after", and "transcribe timed" to
/// "transcribe_timed" when that name is the only one that fits and is no
/// ordinary phrase (three words or more, or one uncommon word). Text already
/// written as a name, a path or a link is left alone.
pub fn apply(text: &str, index: &Index) -> String {
    apply_except::<&str>(text, index, &[])
}

/// Like [`apply`], leaving alone any words that one of `heard` (a Vocabulary
/// rule's heard forms) matches, so the user's own rule still finds them.
pub fn apply_except<S: AsRef<str>>(text: &str, index: &Index, heard: &[S]) -> String {
    if index.files.is_empty() && index.spoken.is_empty() {
        return text.to_string();
    }
    let cs = chunks(text);
    let kept = protected(text, &cs, heard);
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    let mut i = 0;
    while i < cs.len() {
        let found = written_file(text, cs[i], index)
            .map(|name| (i, name))
            .or_else(|| file_at(text, &cs, i, index))
            .or_else(|| underscore_at(text, &cs, i, index))
            .or_else(|| split_at(text, &cs, i, index));
        match found {
            Some((last, _)) if kept[i..=last].iter().any(|&k| k) => i += 1,
            Some((last, name)) => {
                out.push_str(&text[pos..cs[i].core_start]);
                out.push_str(name);
                pos = cs[last].core_end;
                i = last + 1;
            }
            None => i += 1,
        }
    }
    out.push_str(&text[pos..]);
    out
}

/// A file name the recognizer already wrote with its dots ("app.tsx"), in
/// the casing of the one real file it names. Paths and links are not names.
fn written_file<'a>(text: &str, c: Chunk, index: &'a Index) -> Option<&'a str> {
    let core = c.core(text);
    let named = core.contains('.') && core.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-'));
    if !named || c.lead(text).contains(['/', '\\', ':']) || c.trail(text).contains(['/', '\\', ':', '@']) {
        return None;
    }
    only(index.file_keys.get(&file_key(core)?)).filter(|name| *name != core)
}

/// A spoken file name starting at chunk `i`: the last chunk it takes and the
/// real name. Parts are cut by "dot", by the recognizer's own full stop
/// ("controller. rs") or, before a final extension word the index knows and
/// that is no common word, by nothing ("controller rs", as the plain style
/// leaves it). Words within a part are joined: "r s" is "rs".
fn file_at<'a>(text: &str, cs: &[Chunk], i: usize, index: &'a Index) -> Option<(usize, &'a str)> {
    if !cs[i].word(text) || cs[i].trail(text).contains(['/', '\\', ':', '@']) {
        return None;
    }
    let mut segs: Vec<String> = vec![String::new()];
    let mut best = None;
    for (k, c) in cs.iter().enumerate().skip(i).take(MAX_SPAN) {
        let word = c.core(text).to_lowercase();
        let dot_word = word == "dot" && c.bare(text);
        if k > i && !c.word(text) || k > i && !c.lead(text).is_empty() {
            break;
        }
        if dot_word {
            if segs.last().is_some_and(String::is_empty) {
                break;
            }
            segs.push(String::new());
            continue;
        }
        // A word with no dot before it may also start the extension.
        let joined = segs.last().is_some_and(|s| !s.is_empty()) && !common(&word) && word.chars().count() >= 2;
        segs.last_mut().expect("never empty").push_str(&word);
        if segs.len() >= 2 {
            if let Some(name) = only(index.file_keys.get(&segs.join("."))) {
                best = Some((k, name));
            }
        } else if joined {
            let last = segs[0].len() - word.len();
            let key = format!("{}.{}", &segs[0][..last], word);
            let exts_known = index.file_keys.keys().any(|f| f.ends_with(&format!(".{word}")));
            if exts_known && k > i {
                if let Some(name) = only(index.file_keys.get(&key)) {
                    best = Some((k, name));
                }
            }
        }
        let trail = c.trail(text);
        if trail == "." && segs.last().is_some_and(|s| !s.is_empty()) {
            segs.push(String::new());
        } else if !trail.is_empty() {
            break;
        }
    }
    best
}

/// "key underscore after": words joined by spoken underscores, to a
/// snake_case name in the index.
fn underscore_at<'a>(text: &str, cs: &[Chunk], i: usize, index: &'a Index) -> Option<(usize, &'a str)> {
    let mut joined = String::new();
    let mut best = None;
    let mut k = i;
    while k < cs.len() && k < i + MAX_SPAN {
        let c = cs[k];
        if !c.word(text) || (k > i && !c.lead(text).is_empty()) {
            break;
        }
        joined.push_str(&c.core(text).to_lowercase());
        if k > i {
            if let Some(list) = index.snake.get(&joined) {
                let exact = list.iter().find(|n| **n == joined);
                best = exact.map(String::as_str).or(only(Some(list))).map(|n| (k, n)).or(best);
            }
        }
        let next = cs.get(k + 1);
        let more = c.trail(text).is_empty()
            && next.is_some_and(|n| n.bare(text) && n.core(text).eq_ignore_ascii_case("underscore"));
        if !more {
            break;
        }
        joined.push('_');
        k += 2;
    }
    best
}

/// "transcribe timed": 2 to 4 words that are exactly the words of one code
/// name, longest first, never an ordinary phrase.
fn split_at<'a>(text: &str, cs: &[Chunk], i: usize, index: &'a Index) -> Option<(usize, &'a str)> {
    let mut words: Vec<String> = Vec::new();
    let mut best = None;
    for (k, c) in cs.iter().enumerate().skip(i).take(4) {
        if !c.word(text) || (k > i && !c.lead(text).is_empty()) {
            break;
        }
        words.push(c.core(text).to_lowercase());
        let safe = words.len() >= 3 || words.iter().any(|w| !common(w));
        if words.len() >= 2 && safe {
            if let Some(name) = only(index.spoken.get(&words.join(" "))) {
                best = Some((k, name));
            }
        }
        if !c.trail(text).is_empty() {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    /// A fresh folder for one test, removed when dropped.
    struct Tree(PathBuf);

    impl Tree {
        fn new(tag: &str) -> Self {
            let root = std::env::temp_dir().join(format!("yapp-project-{tag}-{}", std::process::id())).join("yapp");
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Tree(root)
        }
        fn file(&self, rel: &str, body: &str) -> &Self {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
            self
        }
        /// Sets a file's change time `secs` after the epoch.
        fn age(&self, rel: &str, secs: u64) -> &Self {
            let f = fs::File::options().write(true).open(self.0.join(rel)).unwrap();
            f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
            self
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn names(list: &[Named]) -> Vec<&str> {
        list.iter().map(|n| n.name.as_str()).collect()
    }

    /// A small copy of this repository's layout.
    fn sample(tag: &str) -> (Tree, Index) {
        let t = Tree::new(tag);
        t.file("src-tauri/src/controller.rs", "fn key_after() {} let preview_gap = transcribe_timed(); struct StatePayload;")
            .file("src/App.tsx", "const livePreview = 1; type AppStyle = string;")
            .file("src-tauri/tauri.conf.json", "{}")
            .file("crates/yapp-core/src/file_job.rs", "")
            .file("crates/yapp-core/Cargo.toml", "name = \"yapp-core\"");
        let index = scan(&t.0);
        (t, index)
    }

    #[test]
    fn skips_gitignored_hidden_and_build_folders() {
        let t = Tree::new("skip");
        t.file(".gitignore", "# comment\n/secret/\n*.log\ngen/*.rs\n")
            .file("src/keep.rs", "")
            .file("secret/hidden.rs", "")
            .file("src/run.log", "")
            .file("gen/made.rs", "")
            .file("node_modules/lib/x.js", "")
            .file("target/debug/out.rs", "")
            .file(".git/config.rs", "");
        let index = scan(&t.0);
        assert_eq!(names(&index.files), ["keep.rs"]);
        assert!(!names(&index.dirs).iter().any(|d| ["secret", "node_modules", "target", ".git"].contains(d)));
    }

    #[test]
    fn scanning_is_bounded_by_depth_and_file_count() {
        let t = Tree::new("bounds");
        let deep: String = (0..MAX_DEPTH + 2).map(|i| format!("d{i}/")).collect();
        t.file(&format!("{deep}deep.rs"), "").file("top.rs", "");
        assert_eq!(names(&scan(&t.0).files), ["top.rs"]);

        let t = Tree::new("count");
        for n in 0..MAX_FILES + 20 {
            t.file(&format!("f{n}.txt"), "");
        }
        assert_eq!(scan(&t.0).files.len(), MAX_FILES);
    }

    #[test]
    fn names_rank_by_last_change_and_identifiers_are_multi_part() {
        let t = Tree::new("rank");
        t.file("old.rs", "fn old_thing() {}").file("new.rs", "fn fresh_name() {} let x = the; HTTPServer").age("old.rs", 1000);
        let index = scan(&t.0);
        assert_eq!(names(&index.files), ["new.rs", "old.rs"]);
        assert_eq!(names(&index.idents), ["fresh_name", "HTTPServer", "old_thing"]);
        assert_eq!(parts("HTTPServer"), ["http", "server"]);
    }

    #[test]
    fn steering_takes_uncommon_words_from_recent_names() {
        let t = Tree::new("steer");
        t.file("src/old_symphonia.rs", "").file("src/vocab.rs", "fn check_main_style() {} let x = parakeet_model;");
        t.age("src/old_symphonia.rs", 1000);
        let index = scan(&t.0);
        let phrases = index.steering_phrases(STEERING);
        // File and folder names come before code names.
        assert_eq!(phrases.iter().position(|p| p == "symphonia"), Some(2), "{phrases:?}");
        assert_eq!(phrases.first().map(String::as_str), Some("vocab"));
        for w in ["parakeet", "symphonia", "yapp"] {
            assert!(phrases.contains(&w.to_string()), "{w} in {phrases:?}");
        }
        // Common, short and generic words never steer.
        for w in ["check", "main", "style", "model", "src", "old"] {
            assert!(!phrases.contains(&w.to_string()), "{w} in {phrases:?}");
        }
        assert_eq!(index.steering_phrases(2).len(), 2);
    }

    #[test]
    fn spoken_file_names_take_the_files_casing() {
        let (_t, index) = sample("files");
        for (said, written) in [
            ("in controller dot rs", "in controller.rs"),
            ("Open app dot tsx.", "Open App.tsx."),
            ("edit tauri dot conf dot json please", "edit tauri.conf.json please"),
            ("look at controller. rs now", "look at controller.rs now"),
            ("look at controller rs now", "look at controller.rs now"),
            ("see controller dot r s", "see controller.rs"),
            ("open app dot t s x", "open App.tsx"),
            ("the file job dot rs code", "the file_job.rs code"),
            ("Cargo dot toml", "Cargo.toml"),
            ("see app.tsx, then cargo.toml", "see App.tsx, then Cargo.toml"),
        ] {
            assert_eq!(apply(said, &index), written, "{said}");
        }
    }

    #[test]
    fn spoken_code_names_resolve_only_when_safe() {
        let (_t, index) = sample("idents");
        for (said, written) in [
            ("call key underscore after", "call key_after"),
            ("Key underscore after.", "key_after."),
            ("then transcribe timed runs", "then transcribe_timed runs"),
            ("set preview gap", "set preview_gap"),
            ("the state payload", "the StatePayload"),
            ("the live preview flag", "the livePreview flag"),
            ("in yapp core", "in yapp-core"),
        ] {
            assert_eq!(apply(said, &index), written, "{said}");
        }
    }

    #[test]
    fn ordinary_english_and_written_names_are_left_alone() {
        let (_t, index) = sample("plain");
        for said in [
            "press a key after the beep",
            "check the main style",
            "the app style is nice",
            "the key, after all, is time",
            "see https://example.com/controller.rs and src/App.tsx",
            "already controller.rs and key_after",
            "a dot on the map",
        ] {
            assert_eq!(apply(said, &index), said);
        }
    }

    #[test]
    fn a_name_two_files_share_is_left_alone() {
        let t = Tree::new("ambiguous");
        t.file("a/App.tsx", "").file("b/app.tsx", "");
        assert_eq!(apply("open app dot tsx", &scan(&t.0)), "open app dot tsx");
    }

    #[test]
    fn merged_folders_resolve_names_from_both() {
        let (a, b) = (Tree::new("merge-a"), Tree::new("merge-b"));
        a.file("alpha.rs", "");
        b.file("beta.py", "");
        let mut index = scan(&a.0);
        index.merge(scan(&b.0));
        assert_eq!(apply("alpha dot rs and beta dot py", &index), "alpha.rs and beta.py");
    }
}
