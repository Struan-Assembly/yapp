//! Voice snippets: saying only a saved cue pastes the saved text.

use crate::cleanup::is_filler;

/// A cue and the text pasted when the whole dictation is that cue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snippet {
    /// Short spoken phrase, for example "my address".
    pub cue: String,
    /// Pasted exactly as typed, line breaks included.
    pub text: String,
}

/// The cue's words: lowercase, punctuation around each word dropped, fillers
/// dropped.
fn words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| !w.is_empty() && !is_filler(w))
        .collect()
}

/// The text of the snippet whose cue is the whole `transcript`, ignoring case,
/// punctuation, filler words and surrounding whitespace. A cue inside a longer
/// dictation never matches. Rows with an empty cue or empty text are skipped;
/// when two cues match, the longer saved cue wins. Pass the transcript as the
/// model wrote it, before cleanup.
pub fn find<'a>(transcript: &str, snippets: &'a [Snippet]) -> Option<&'a str> {
    let heard = words(transcript);
    if heard.is_empty() {
        return None;
    }
    snippets
        .iter()
        .filter(|s| !s.text.trim().is_empty() && words(&s.cue) == heard)
        .max_by_key(|s| s.cue.trim().len())
        .map(|s| s.text.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr() -> Vec<Snippet> {
        vec![Snippet { cue: "my address".into(), text: "12 High St\nLeeds\nLS1 1AA".into() }]
    }

    #[test]
    fn whole_dictation_fires() {
        assert_eq!(find("my address", &addr()), Some("12 High St\nLeeds\nLS1 1AA"));
    }

    #[test]
    fn model_punctuation_capitals_and_spacing_are_ignored() {
        assert!(find("  My address.\n", &addr()).is_some());
        assert!(find("\"My Address!\"", &addr()).is_some());
    }

    #[test]
    fn filler_words_are_ignored() {
        assert!(find("Um, my address", &addr()).is_some());
        assert!(find("my uh address.", &addr()).is_some());
    }

    #[test]
    fn cue_inside_a_longer_dictation_does_not_fire() {
        assert_eq!(find("send it to my address please", &addr()), None);
        assert_eq!(find("my address is 5 Oak Road", &addr()), None);
    }

    #[test]
    fn line_breaks_in_the_text_are_kept() {
        let rows = addr();
        let text = find("my address", &rows).unwrap();
        assert_eq!(text.lines().count(), 3);
    }

    #[test]
    fn rows_with_an_empty_cue_or_text_are_skipped() {
        let rows = vec![
            Snippet { cue: "".into(), text: "x".into() },
            Snippet { cue: "my address".into(), text: "  ".into() },
        ];
        assert_eq!(find("my address", &rows), None);
        assert_eq!(find("", &rows), None);
    }

    #[test]
    fn longest_saved_cue_wins() {
        let rows = vec![
            Snippet { cue: "my address".into(), text: "short".into() },
            Snippet { cue: "My address,".into(), text: "long".into() },
        ];
        assert_eq!(find("my address", &rows), Some("long"));
    }
}
