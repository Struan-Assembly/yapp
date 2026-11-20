//! Recent dictations of this session, kept in memory only so they can be
//! copied again. Never written to disk or logs; gone when Yapp quits.

use std::collections::VecDeque;

use serde::Serialize;

/// How many dictations are kept.
pub const CAP: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub text: String,
    /// When it was delivered, in unix milliseconds.
    pub at: u64,
}

#[derive(Default)]
pub struct History {
    entries: VecDeque<Entry>,
}

impl History {
    /// Adds a dictation at the front, dropping the oldest past the cap.
    /// Returns false when the text is blank and nothing was added.
    pub fn push(&mut self, text: &str, at: u64) -> bool {
        if text.trim().is_empty() {
            return false;
        }
        self.entries.push_front(Entry { text: text.to_string(), at });
        self.entries.truncate(CAP);
        true
    }

    /// Removes the entry delivered at `at`. Returns false when it was gone.
    pub fn remove(&mut self, at: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.at != at);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Newest first.
    pub fn entries(&self) -> Vec<Entry> {
        self.entries.iter().cloned().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entry delivered at `at`. Looked up by time, not position, so an
    /// entry added in between never shifts which one is found.
    pub fn find(&self, at: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.at == at)
    }
}

/// A one-line menu label: whitespace collapsed, cut to about 40 characters.
pub fn label(text: &str) -> String {
    const MAX: usize = 40;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX {
        return line;
    }
    let cut: String = line.chars().take(MAX).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_newest_twenty() {
        let mut h = History::default();
        for i in 0..25 {
            h.push(&format!("dictation {i}"), i);
        }
        let entries = h.entries();
        assert_eq!(entries.len(), CAP);
        assert_eq!(entries.last().unwrap().text, "dictation 5");
    }

    #[test]
    fn newest_comes_first() {
        let mut h = History::default();
        h.push("first", 1);
        h.push("second", 2);
        assert_eq!(h.entries()[0], Entry { text: "second".into(), at: 2 });
        assert_eq!(h.entries()[1].text, "first");
    }

    #[test]
    fn skips_blank_text() {
        let mut h = History::default();
        assert!(!h.push("", 1));
        assert!(!h.push("  \n", 2));
        assert!(h.entries().is_empty());
    }

    #[test]
    fn clear_empties_the_list() {
        let mut h = History::default();
        h.push("one", 1);
        h.push("two", 2);
        h.clear();
        assert!(h.entries().is_empty());
        assert!(h.is_empty());
    }

    #[test]
    fn remove_drops_only_the_entry_at_that_time() {
        let mut h = History::default();
        h.push("first", 10);
        h.push("second", 20);
        h.push("third", 30);
        assert!(h.remove(20));
        let texts: Vec<_> = h.entries().into_iter().map(|e| e.text).collect();
        assert_eq!(texts, ["third", "first"]);
        assert!(!h.remove(20));
    }

    #[test]
    fn finds_an_entry_by_time_after_newer_ones_arrive() {
        let mut h = History::default();
        h.push("first", 10);
        h.push("second", 20);
        assert_eq!(h.find(10).unwrap().text, "first");
        assert!(h.find(30).is_none());
    }
}
