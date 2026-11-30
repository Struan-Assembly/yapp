//! Writing styles: how a transcript is shaped for the app it goes into, by
//! rules alone. Sentences for email and documents, casual for chat, plain for
//! code editors and terminals.

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Full sentences: a capital to start and punctuation to end.
    #[default]
    Sentences,
    /// Chat: no full stop at the end of the message.
    Casual,
    /// Code and terminals: no capitals at sentence starts and no . , ! ?
    Plain,
}

/// Shapes `text` for `style`. Line breaks from spoken commands are kept.
pub fn apply(text: &str, style: Style) -> String {
    match style {
        Style::Sentences => sentences(text),
        Style::Casual => casual(text),
        Style::Plain => plain(text),
    }
}

/// The line breaks at the end of `text`, which "new line" or "new
/// paragraph" said last leaves there.
fn trailing_breaks(text: &str) -> String {
    text[text.trim_end().len()..].chars().filter(|c| *c == '\n').collect()
}

fn sentences(text: &str) -> String {
    let body = text.trim_end();
    let Some(i) = body.find(char::is_alphanumeric) else { return body.to_string() + &trailing_breaks(text) };
    let first = body[i..].chars().next().unwrap_or_default();
    let mut out = format!("{}{}{}", &body[..i], first.to_uppercase(), &body[i + first.len_utf8()..]);
    if out.ends_with(char::is_alphanumeric) {
        out.push('.');
    }
    out + &trailing_breaks(text)
}

fn casual(text: &str) -> String {
    let body = text.trim_end();
    let out = match body.strip_suffix('.') {
        // "etc..." and "..." keep their dots.
        Some(rest) if !rest.ends_with('.') && !ends_with_abbreviation(rest) => rest.to_string(),
        _ => body.to_string(),
    };
    out + &trailing_breaks(text)
}

/// "p.m", "e.g", "U.S": the last word is single letters joined by dots.
fn ends_with_abbreviation(rest: &str) -> bool {
    let word = rest.rsplit(char::is_whitespace).next().unwrap_or("");
    let mut parts = word.split('.');
    let all_letters = |p: &str| p.chars().count() == 1 && p.chars().all(char::is_alphabetic);
    word.contains('.') && parts.all(all_letters)
}

fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start_of_sentence = true;
    let mut pos = 0;
    for (start, end) in tokens(text) {
        let gap = &text[pos..start];
        if gap.contains('\n') {
            start_of_sentence = true;
        }
        out.push_str(gap);
        let token = &text[start..end];
        let core_end = token.rfind(|c: char| c.is_alphanumeric()).map_or(0, |i| {
            i + token[i..].chars().next().map_or(0, char::len_utf8)
        });
        let (word, trail) = token.split_at(core_end);
        let ends_sentence = trail.trim_end_matches(['"', '\'', ')', ']', '”', '’']).ends_with(['.', '?', '!']);
        if start_of_sentence {
            out.push_str(&lower_initial(word));
        } else {
            out.push_str(word);
        }
        out.extend(trail.chars().filter(|c| !matches!(c, '.' | ',' | '!' | '?')));
        start_of_sentence = ends_sentence;
        pos = end;
    }
    out.push_str(&text[pos..]);
    out
}

/// "The" becomes "the". "I", "I'm", acronyms ("API") and mixed case
/// ("iPhone", "OpenAI") are left alone.
fn lower_initial(word: &str) -> String {
    let lead_len = word.find(|c: char| c.is_alphanumeric()).unwrap_or(word.len());
    let (lead, core) = word.split_at(lead_len);
    let mut chars = core.chars();
    let Some(first) = chars.next() else { return word.to_string() };
    let rest = chars.as_str();
    let is_i = first == 'I' && (rest.is_empty() || rest.starts_with(['\'', '’']));
    let rest_has_upper = rest.chars().any(char::is_uppercase);
    if !first.is_uppercase() || is_i || rest_has_upper {
        return word.to_string();
    }
    format!("{lead}{}{rest}", first.to_lowercase())
}

/// Byte ranges of the whitespace-separated tokens.
fn tokens(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_break_said_last_is_kept() {
        assert_eq!(apply("see you then\n", Style::Sentences), "See you then.\n");
        assert_eq!(apply("See you then.\n\n", Style::Casual), "See you then\n\n");
    }

    #[test]
    fn sentences_start_with_a_capital_and_end_with_punctuation() {
        assert_eq!(apply("see you at three", Style::Sentences), "See you at three.");
        assert_eq!(apply("See you at three?", Style::Sentences), "See you at three?");
        assert_eq!(apply("\"quoted\" start", Style::Sentences), "\"Quoted\" start.");
        assert_eq!(apply("Hello.\n\nthanks", Style::Sentences), "Hello.\n\nthanks.");
        assert_eq!(apply("", Style::Sentences), "");
    }

    #[test]
    fn casual_drops_only_the_last_full_stop() {
        assert_eq!(apply("Sounds good. See you at three.", Style::Casual), "Sounds good. See you at three");
        assert_eq!(apply("See you at three?", Style::Casual), "See you at three?");
        assert_eq!(apply("Wait...", Style::Casual), "Wait...");
    }

    #[test]
    fn casual_keeps_the_dot_of_an_abbreviation() {
        assert_eq!(apply("Call me at 5 p.m.", Style::Casual), "Call me at 5 p.m.");
        assert_eq!(apply("Bring snacks, e.g.", Style::Casual), "Bring snacks, e.g.");
        assert_eq!(apply("Made in the U.S.", Style::Casual), "Made in the U.S.");
        assert_eq!(apply("See you at three.", Style::Casual), "See you at three");
    }

    #[test]
    fn plain_drops_capitals_and_punctuation_but_keeps_names() {
        assert_eq!(apply("Run the tests. Then push.", Style::Plain), "run the tests then push");
        assert_eq!(apply("Fix the API, then ship it.", Style::Plain), "fix the API then ship it");
        assert_eq!(apply("I think OpenAI changed it. iPhone works.", Style::Plain), "I think OpenAI changed it iPhone works");
        assert_eq!(apply("Install Node, then run it.", Style::Plain), "install Node then run it");
        assert_eq!(apply("First line.\nSecond line.", Style::Plain), "first line\nsecond line");
        assert_eq!(apply("Version 3.5 is out.", Style::Plain), "version 3.5 is out");
        assert_eq!(apply("I'm done.", Style::Plain), "I'm done");
    }
}
