//! Tidy: removes what people say but don't mean to write. A small tagger model
//! labels every word of the transcript: delete it (a false start, a repeat, a
//! filler, the wrong half of "Tuesday, no wait, Thursday") or keep it, with
//! its trailing punctuation and first letter fixed where a deletion left a
//! seam. It can only delete words and fix punctuation and capitals, never add
//! or change a word, so it cannot invent text.
//!
//! The model is Yapp's own (ModernBERT-base fine-tuned for this, int8), in
//! [`TIDY_FILES`]. Its labels are read from its `config.json`, so the app and
//! the model always agree on what each label means.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use ort::session::builder::GraphOptimizationLevel;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::{InputSequence, Tokenizer};

/// The files of the tidy model, in its own folder.
pub const TIDY_FILES: [&str; 3] = ["tagger.onnx", "tokenizer.json", "config.json"];

/// How sure the model must be before a word is deleted. Below this the word
/// is kept, with the best keep label. Measured on 160 held-out dictations:
/// at 0.5 the model cut parts of phrases it was unsure about ("think we're
/// good to go" for "I think, I think, we're good to go"); at 0.8 it made the
/// fewest mistakes.
const DELETE_CONFIDENCE: f32 = 0.8;

/// How sure the model must be before a word starts a paragraph or a list
/// item: the summed chance of every keep label with that break. Below this
/// the word gets the best keep label with no break. Chosen to match
/// [`DELETE_CONFIDENCE`], not measured: a wrong break changes the layout of
/// the whole dictation, so it needs the same certainty as a deletion.
const BREAK_CONFIDENCE: f32 = 0.8;

/// Longest line the tagger reads at once, in words. Longer lines are tagged in
/// pieces of this size.
const MAX_WORDS: usize = 150;

/// What to do with one word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Label {
    Delete,
    Keep { punct: Punct, case: Case, brk: Break },
}

/// What comes before the word: a space, a blank line, or the start of a list
/// item. Tidy v2 models know only [`Break::None`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    None,
    Paragraph,
    Bullet,
    Numbered,
}

/// The word's trailing `, . ? !` after tidying.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Punct {
    Keep,
    None,
    Set(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Keep,
    Upper,
    Lower,
}

impl Label {
    /// Parses a label name from the model's config: `D`, `K|<punct>|<case>`
    /// (Tidy v2, no break) or `K|<punct>|<case>|<break>` with `none`, `para`,
    /// `bullet` or `num`.
    pub fn parse(name: &str) -> Option<Self> {
        if name == "D" {
            return Some(Label::Delete);
        }
        let mut parts = name.split('|');
        if parts.next()? != "K" {
            return None;
        }
        let punct = match parts.next()? {
            "keep" => Punct::Keep,
            "none" => Punct::None,
            p if p.len() == 1 && ",.?!".contains(p) => Punct::Set(p.chars().next()?),
            _ => return None,
        };
        let case = match parts.next()? {
            "keep" => Case::Keep,
            "upper" => Case::Upper,
            "lower" => Case::Lower,
            _ => return None,
        };
        let brk = match parts.next() {
            None => Break::None,
            Some("none") => Break::None,
            Some("para") => Break::Paragraph,
            Some("bullet") => Break::Bullet,
            Some("num") => Break::Numbered,
            Some(_) => return None,
        };
        parts.next().is_none().then_some(Label::Keep { punct, case, brk })
    }

    fn brk(&self) -> Break {
        match self {
            Label::Keep { brk, .. } => *brk,
            Label::Delete => Break::None,
        }
    }

    fn set_brk(&mut self, to: Break) {
        if let Label::Keep { brk, .. } = self {
            *brk = to;
        }
    }
}

/// Applies one label per word and joins the result with spaces, or with the
/// label's break: a blank line, `- ` for a bullet, `1. `, `2. ` for each
/// numbered item, counting again from 1 after any other break.
pub fn apply(words: &[&str], labels: &[Label]) -> String {
    let mut out = String::new();
    let mut number = 0;
    let mut first = true;
    for (word, label) in words.iter().zip(labels) {
        let Label::Keep { punct, case, brk } = *label else { continue };
        let newline = if first { "" } else { "\n" };
        match brk {
            Break::None if !first => out.push(' '),
            Break::None => {}
            Break::Paragraph => out.push_str(if first { "" } else { "\n\n" }),
            Break::Bullet => out.push_str(&format!("{newline}- ")),
            Break::Numbered => {
                number += 1;
                out.push_str(&format!("{newline}{number}. "));
            }
        }
        if !matches!(brk, Break::None | Break::Numbered) {
            number = 0;
        }
        first = false;
        let core = word.trim_end_matches([',', '.', '?', '!']);
        let trail = &word[core.len()..];
        let core = match case {
            Case::Keep => core.to_string(),
            Case::Upper => upper_first(core),
            Case::Lower => lower_first(core),
        };
        let trail = match punct {
            Punct::Keep => trail.to_string(),
            Punct::None => String::new(),
            Punct::Set(c) => c.to_string(),
        };
        out.push_str(&core);
        out.push_str(&trail);
    }
    out
}

fn upper_first(w: &str) -> String {
    let mut c = w.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// Lowercases the first letter, except "I", "I'm" and words that look like an
/// acronym or a name with inner capitals ("NASA", "iPhone" stays as is).
fn lower_first(w: &str) -> String {
    let rest_has_upper = w.chars().skip(1).any(char::is_uppercase);
    if w == "I" || w.starts_with("I'") || w.starts_with("I’") || rest_has_upper {
        return w.to_string();
    }
    let mut c = w.chars();
    c.next().map_or_else(String::new, |f| f.to_lowercase().chain(c).collect())
}

/// The spoken commands of [`crate::cleanup`], never deleted.
const COMMANDS: [(&str, &str); 5] =
    [("new", "line"), ("new", "paragraph"), ("scratch", "that"), ("press", "enter"), ("press", "tab")];

const FILLERS: [&str; 8] = ["um", "uh", "er", "erm", "hmm", "ah", "mm", "like"];

/// Words people mean to write even when they open a sentence: never deleted
/// on their own. The model learned to drop "So," and cut it from "And so, my
/// fellow Americans".
const MEANT: [&str; 6] = ["so", "well", "basically", "actually", "okay", "and"];

/// Puts back deletions the transcript gives no sign of. A speech recognizer
/// sets a false start or a correction off with a comma or a full stop, so a
/// deleted run must end at punctuation, be only fillers, or be said again
/// word for word right after it ("the the report"). Otherwise the run and the
/// seam fix on the word after it are undone. Without this the model, on text
/// with little punctuation, cut a "for" out of "can do for you ask what you
/// can do for your country".
const UNCHANGED: Label = Label::Keep { punct: Punct::Keep, case: Case::Keep, brk: Break::None };

/// Puts back the deleted run `labels[from..to]` and undoes the seam fix on the
/// word after it. A break the model gave that word moves to the first word
/// put back, which now starts the paragraph or item.
fn restore(labels: &mut [Label], from: usize, to: usize) {
    let brk = labels.get(to).map_or(Break::None, Label::brk);
    for l in &mut labels[from..to] {
        *l = UNCHANGED;
    }
    labels[from].set_brk(brk);
    if let Some(next) = labels.get_mut(to) {
        *next = UNCHANGED;
    }
}

/// Words of filler phrases, which [`keep_fillers`] puts back.
const FILLER_WORDS: [&str; 16] =
    ["um", "uh", "er", "erm", "hmm", "ah", "mm", "like", "you", "know", "i", "mean", "sort", "kind", "of", "basically"];

/// Puts back deleted runs made only of filler words, for when the user has
/// turned off Remove filler words: the model removes fillers too.
pub fn keep_fillers(words: &[&str], labels: &mut [Label]) {
    let core = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase();
    let mut i = 0;
    while i < labels.len() {
        if labels[i] != Label::Delete {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < labels.len() && labels[end] == Label::Delete {
            end += 1;
        }
        if words[i..end].iter().all(|w| FILLER_WORDS.contains(&core(w).as_str())) {
            restore(labels, i, end);
        }
        i = end;
    }
}

pub fn guard(words: &[&str], labels: &mut [Label]) {
    let core = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase();
    // Spoken commands are for the command rules that run after the model,
    // which must see them exactly as the recognizer wrote them: both words,
    // and the pause before them, which the rules look for.
    for i in 0..words.len().saturating_sub(1) {
        if COMMANDS.contains(&(core(words[i]).as_str(), core(words[i + 1]).as_str())) {
            for l in &mut labels[i..i + 2] {
                *l = UNCHANGED;
            }
            if let Some(Label::Keep { punct, .. }) = i.checked_sub(1).and_then(|p| labels.get_mut(p)) {
                *punct = Punct::Keep;
            }
            // The command makes its own break; one from the model after it
            // would double it.
            if let Some(next) = labels.get_mut(i + 2) {
                next.set_brk(Break::None);
            }
        }
    }
    let mut i = 0;
    while i < labels.len() {
        if labels[i] != Label::Delete {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < labels.len() && labels[end] == Label::Delete {
            end += 1;
        }
        let run = &words[i..end];
        if run.iter().all(|w| MEANT.contains(&core(w).as_str())) {
            restore(labels, i, end);
            i = end;
            continue;
        }
        let punctuated = run.last().is_some_and(|w| w.ends_with([',', '.', '?', '!']));
        let fillers = run.iter().all(|w| FILLERS.contains(&core(w).as_str()));
        let corrected = ends_in_correction(run);
        // Said again right after, ignoring fillers in the run: "the the",
        // "am uh am".
        let spoken: Vec<String> =
            run.iter().map(|w| core(w)).filter(|w| !FILLERS.contains(&w.as_str())).collect();
        let repeated = !spoken.is_empty()
            && end + spoken.len() <= words.len()
            && spoken.iter().zip(&words[end..end + spoken.len()]).all(|(a, b)| *a == core(b));
        // A figure goes only when a correction marks it ("four, no, five",
        // "50, wait, 45") or when it is said again after a pause ("2, 2
        // loaves"). "twenty twenty" is a year, not a stutter, and "minus
        // eighteen, then minus fifteen" is a list, not a false start.
        let figure = (i..end).any(|k| is_figure(words, k));
        let marked = corrected
            || punctuated && repeated
            || run.last().is_some_and(|w| matches!(core(w).as_str(), "no" | "wait" | "actually"));
        if figure && !marked || !(punctuated || fillers || repeated || corrected) {
            restore(labels, i, end);
        }
        i = end;
    }
    guard_breaks(labels);
}

/// Takes out breaks the dictation gives no room for: a blank line before the
/// first word, and a list of one item, so "first time I saw it" never becomes
/// a list. A list is a run of items of one kind, ended by a blank line, an
/// item of the other kind or the end of the line.
pub fn guard_breaks(labels: &mut [Label]) {
    if let Some(first) = labels.iter_mut().find(|l| **l != Label::Delete) {
        if first.brk() == Break::Paragraph {
            first.set_brk(Break::None);
        }
    }
    let mut items: Vec<usize> = Vec::new();
    let mut kind = Break::None;
    let end_list = |items: &mut Vec<usize>, labels: &mut [Label]| {
        if items.len() == 1 {
            labels[items[0]].set_brk(Break::None);
        }
        items.clear();
    };
    for i in 0..labels.len() {
        match labels[i].brk() {
            Break::None => {}
            Break::Paragraph => end_list(&mut items, labels),
            b => {
                if b != kind {
                    end_list(&mut items, labels);
                    kind = b;
                }
                items.push(i);
            }
        }
    }
    end_list(&mut items, labels);
}

/// Takes every break out, for text that must stay one line of words.
pub fn strip_breaks(labels: &mut [Label]) {
    for l in labels {
        l.set_brk(Break::None);
    }
}

/// Number words, apart from "one" and "oh" (see [`is_figure`]).
const NUMBER_WORDS: [&str; 32] = [
    "zero", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen",
    "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty", "thirty", "forty", "fifty",
    "sixty", "seventy", "eighty", "ninety", "hundred", "thousand", "million", "billion", "trillion",
];

/// Whether `words[k]` is part of a figure: digits, or a number word. "one"
/// counts only next to another number word ("twenty one", "one fifty"), so
/// "the red one" stays a pronoun. "oh" counts only next to one too ("twenty
/// oh five"), so it stays an exclamation.
fn is_figure(words: &[&str], k: usize) -> bool {
    let core = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    let number = |w: &str| NUMBER_WORDS.contains(&w);
    let w = core(words[k]);
    if w.chars().any(|c| c.is_ascii_digit()) || number(&w) {
        return true;
    }
    let beside = |j: Option<usize>| j.and_then(|j| words.get(j)).is_some_and(|n| number(&core(n)));
    (w == "one" || w == "oh") && (beside(k.checked_sub(1)) || beside(Some(k + 1)))
}

/// Whether a tidied line is safe to use instead of the original: something
/// must be left, and a long line may lose at most half its words. Up to four
/// words may go from any line, since a short dictation can be mostly a
/// correction: "Tuesday. No wait. Thursday." keeps one word of four.
pub fn acceptable(words: &[&str], labels: &[Label]) -> bool {
    let deleted = labels.iter().filter(|l| **l == Label::Delete).count();
    if deleted == words.len() {
        return false;
    }
    // A short deleted run that ends in a correction phrase ("Alex. I mean,
    // sorry,") is the plainest kind of deletion, so it doesn't count
    // toward the limit.
    let mut counted = 0;
    let mut i = 0;
    while i < labels.len() {
        if labels[i] != Label::Delete {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < labels.len() && labels[end] == Label::Delete {
            end += 1;
        }
        if !(end - i <= 6 && ends_in_correction(&words[i..end])) {
            counted += end - i;
        }
        i = end;
    }
    counted <= 4 || counted * 2 <= words.len()
}

/// Words that end a spoken correction: "sorry", "I mean", "no wait",
/// "cancel that", "never mind", "make that", "or rather", "correction".
fn ends_in_correction(run: &[&str]) -> bool {
    let core = |w: &str| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_lowercase();
    let words: Vec<String> = run.iter().map(|w| core(w)).collect();
    let last = words.last().map(String::as_str);
    let before = words.len().checked_sub(2).map(|i| words[i].as_str());
    matches!(
        (before, last),
        (_, Some("sorry" | "correction"))
            | (Some("i"), Some("mean"))
            | (Some("no"), Some("wait"))
            | (Some("cancel" | "make"), Some("that"))
            | (Some("never"), Some("mind"))
            | (Some("or"), Some("rather"))
    )
}

/// Small words that start a sentence only because a deleted part before them
/// ended with a full stop: "Send it to Alex. Sorry. To Jordan." keeps "To",
/// which reads "Send it To Jordan.". Names are never in this list.
const LOWER_AFTER_SEAM: [&str; 24] = [
    "to", "for", "with", "from", "at", "on", "in", "of", "by", "the", "a", "an", "and", "or", "but", "my", "your",
    "our", "their", "his", "her", "its", "this", "that",
];

/// Lowercases a kept small word that the recognizer capitalised after a
/// sentence that was then deleted, when the kept text before it runs on.
pub fn mend_seams(words: &[&str], labels: &mut [Label]) {
    let mut last_kept: Option<usize> = None;
    for i in 0..words.len() {
        if labels[i] == Label::Delete {
            continue;
        }
        let after_deleted_stop = i > 0
            && labels[i - 1] == Label::Delete
            && words[i - 1].trim_end_matches(['"', '\'', ')']).ends_with(['.', '?', '!']);
        let runs_on = last_kept.is_some_and(|k| {
            let ends = match labels[k] {
                Label::Keep { punct: Punct::Set(c), .. } => ".?!".contains(c),
                Label::Keep { punct: Punct::None, .. } => false,
                _ => words[k].ends_with(['.', '?', '!']),
            };
            !ends
        });
        let core = words[i].trim_end_matches([',', '.', '?', '!']);
        if after_deleted_stop && runs_on && LOWER_AFTER_SEAM.contains(&core.to_lowercase().as_str()) {
            if let Label::Keep { punct, case: Case::Keep | Case::Upper, brk } = labels[i] {
                labels[i] = Label::Keep { punct, case: Case::Lower, brk };
            }
        }
        last_kept = Some(i);
    }
}

/// The label for one word from its logits: delete only when the model gives
/// deleting at least [`DELETE_CONFIDENCE`], otherwise the most likely keep.
/// A keep with a break needs its break at [`BREAK_CONFIDENCE`], summed over
/// the keep labels with that break; otherwise the most likely keep with no
/// break.
fn pick(logits: &[f32], labels: &[Label]) -> usize {
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let exp: Vec<f32> = logits.iter().map(|l| (l - max).exp()).collect();
    let sum: f32 = exp.iter().sum();
    let delete = labels.iter().position(|l| *l == Label::Delete);
    if let Some(d) = delete {
        if exp[d] / sum >= DELETE_CONFIDENCE {
            return d;
        }
    }
    let best = |allowed: &dyn Fn(Break) -> bool| {
        (0..logits.len())
            .filter(|&k| Some(k) != delete && allowed(labels[k].brk()))
            .max_by(|&a, &b| logits[a].total_cmp(&logits[b]))
    };
    let keep = best(&|_| true).unwrap_or(0);
    let brk = labels[keep].brk();
    if brk == Break::None || delete == Some(keep) {
        return keep;
    }
    let chance: f32 = (0..logits.len()).filter(|&k| Some(k) != delete && labels[k].brk() == brk).map(|k| exp[k]).sum::<f32>() / sum;
    if chance >= BREAK_CONFIDENCE {
        return keep;
    }
    best(&|b| b == Break::None).unwrap_or(keep)
}

/// The loaded tidy model.
pub struct Tidy {
    _env: ort::environment::Environment,
    session: Session,
    tokenizer: Tokenizer,
    labels: Vec<Label>,
}

fn ort_err<E: std::fmt::Display>(e: E) -> anyhow::Error {
    anyhow!("ONNX Runtime: {e}")
}

impl Tidy {
    /// Loads the model from a directory holding [`TIDY_FILES`].
    pub fn load(dir: &Path) -> Result<Self> {
        for f in TIDY_FILES {
            if !dir.join(f).is_file() {
                bail!("tidy model file missing: {f}");
            }
        }
        let config: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("config.json"))?)?;
        let id2label = config["id2label"].as_object().context("config.json has no id2label")?;
        let mut labels = vec![None; id2label.len()];
        for (id, name) in id2label {
            let i: usize = id.parse().context("bad label id")?;
            let name = name.as_str().context("bad label name")?;
            *labels.get_mut(i).context("label id out of range")? =
                Some(Label::parse(name).with_context(|| format!("unknown label {name}"))?);
        }
        let labels = labels.into_iter().collect::<Option<Vec<_>>>().context("label ids have gaps")?;

        let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("tokenizer: {e}"))?;
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 4);
        let env = crate::ort_env()?;
        let session = Session::builder(&env)
            .map_err(ort_err)?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(ort_err)?
            .with_intra_threads(threads)
            .map_err(ort_err)?
            .commit_from_file(dir.join("tagger.onnx"))
            .map_err(ort_err)
            .context("loading tagger.onnx")?;
        Ok(Self { _env: env, session, tokenizer, labels })
    }

    /// One label per word.
    pub fn tag(&mut self, words: &[&str]) -> Result<Vec<Label>> {
        let mut out = Vec::with_capacity(words.len());
        for piece in words.chunks(MAX_WORDS) {
            out.extend(self.tag_piece(piece)?);
        }
        Ok(out)
    }

    fn tag_piece(&mut self, words: &[&str]) -> Result<Vec<Label>> {
        let enc = self
            .tokenizer
            .encode(InputSequence::from(words.to_vec()), true)
            .map_err(|e| anyhow!("tokenizer: {e}"))?;
        let ids: Vec<i64> = enc.get_ids().iter().map(|&i| i as i64).collect();
        let n = ids.len();
        let out = self
            .session
            .run(ort::inputs![
                "input_ids" => Tensor::from_array(([1usize, n], ids)).map_err(ort_err)?,
                "attention_mask" => Tensor::from_array(([1usize, n], vec![1i64; n])).map_err(ort_err)?,
            ])
            .map_err(ort_err)?;
        let (shape, logits) = out["logits"].try_extract_tensor::<f32>().map_err(ort_err)?;
        let classes = shape[2] as usize;
        if classes != self.labels.len() {
            bail!("tagger gives {classes} labels, config names {}", self.labels.len());
        }
        // The label of a word is read from its first sub-word token.
        let mut labels = vec![UNCHANGED; words.len()];
        let mut prev = None;
        for (i, word) in enc.get_word_ids().iter().enumerate() {
            if let Some(w) = *word {
                if prev != Some(w) && (w as usize) < words.len() {
                    let row = &logits[i * classes..(i + 1) * classes];
                    let best = pick(row, &self.labels);
                    labels[w as usize] = self.labels[best];
                }
                prev = Some(w);
            }
        }
        Ok(labels)
    }

    /// Tidies text line by line, keeping line breaks. A line the model would
    /// gut (see [`acceptable`]) is left as it was.
    /// `keep_fillers` leaves um, uh, you know and the like in place, for when
    /// Remove filler words is off.
    pub fn run(&mut self, text: &str, keep_fillers: bool) -> Result<String> {
        self.run_with(text, keep_fillers, true)
    }

    /// Like [`Tidy::run`]; with `allow_structure` false (the plain style, for
    /// code and terminals) the model adds no paragraphs or lists.
    pub fn run_with(&mut self, text: &str, keep_fillers: bool, allow_structure: bool) -> Result<String> {
        let mut lines = Vec::new();
        for line in text.split('\n') {
            let words: Vec<&str> = line.split_whitespace().collect();
            if words.is_empty() {
                lines.push(line.to_string());
                continue;
            }
            let mut labels = self.tag(&words)?;
            if !allow_structure {
                strip_breaks(&mut labels);
            }
            guard(&words, &mut labels);
            if keep_fillers {
                self::keep_fillers(&words, &mut labels);
                guard_breaks(&mut labels);
            }
            mend_seams(&words, &mut labels);
            lines.push(if acceptable(&words, &labels) { apply(&words, &labels) } else { line.to_string() });
        }
        Ok(lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: Label = Label::Keep { punct: Punct::Keep, case: Case::Keep, brk: Break::None };

    #[test]
    fn parses_every_label_the_model_uses() {
        assert_eq!(Label::parse("D"), Some(Label::Delete));
        assert_eq!(Label::parse("K|keep|keep"), Some(K));
        assert_eq!(Label::parse("K|,|upper"), Some(Label::Keep { punct: Punct::Set(','), case: Case::Upper, brk: Break::None }));
        assert_eq!(Label::parse("K|none|lower"), Some(Label::Keep { punct: Punct::None, case: Case::Lower, brk: Break::None }));
        assert_eq!(Label::parse("K|;|keep"), None);
        assert_eq!(Label::parse("X"), None);
    }

    #[test]
    fn applies_a_correction() {
        let words = ["Meet", "on", "Tuesday,", "no", "wait,", "Thursday."];
        let d = Label::Delete;
        assert_eq!(apply(&words, &[K, K, d, d, d, K]), "Meet on Thursday.");
    }

    #[test]
    fn fixes_the_seam_after_a_deleted_start() {
        let words = ["Um,", "so", "the", "build", "failed."];
        let up = Label::Keep { punct: Punct::None, case: Case::Upper, brk: Break::None };
        assert_eq!(apply(&words, &[Label::Delete, up, K, K, K]), "So the build failed.");
    }

    #[test]
    fn never_lowercases_i_or_acronyms() {
        let low = Label::Keep { punct: Punct::Keep, case: Case::Lower, brk: Break::None };
        assert_eq!(apply(&["I'm", "NASA", "iPhone", "Then"], &[low, low, low, low]), "I'm NASA iPhone then");
    }

    #[test]
    fn deletes_only_when_sure() {
        let labels = [Label::Delete, K, Label::Keep { punct: Punct::None, case: Case::Keep, brk: Break::None }];
        // Delete at about 0.58: kept, with the likelier keep label.
        assert_eq!(pick(&[2.0, 1.0, 1.5], &labels), 2);
        // Delete at about 0.94: deleted.
        assert_eq!(pick(&[5.0, 1.0, 2.0], &labels), 0);
    }

    #[test]
    fn guard_keeps_only_deletions_the_transcript_marks() {
        let d = Label::Delete;
        let up = Label::Keep { punct: Punct::Keep, case: Case::Upper, brk: Break::None };
        // Unmarked: put back, with the seam fix after it.
        let words = ["can", "do", "for", "you", "ask"];
        let mut labels = [K, K, d, K, up];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, K, K, K, up]);
        let words = ["do", "for", "you"];
        let mut labels = [K, d, up];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, K, K]);
        // Marked by a comma, a filler, or a word for word repeat: kept.
        let words = ["on", "Tuesday,", "no", "wait,", "Thursday."];
        let mut labels = [K, d, d, d, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, d, d, d, K]);
        let words = ["the", "um", "report"];
        let mut labels = [K, d, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, d, K]);
        let words = ["the", "the", "report"];
        let mut labels = [d, K, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [d, K, K]);
    }

    #[test]
    fn guard_keeps_so_and_well() {
        let d = Label::Delete;
        let words = ["And", "so,", "my", "fellow", "Americans."];
        let mut labels = [K, d, K, K, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, K, K, K, K]);
    }

    #[test]
    fn guard_never_deletes_a_spoken_command() {
        let d = Label::Delete;
        let words = ["Call", "Sam.", "Scratch", "that.", "Call", "Jo."];
        let mut labels = [K, K, d, d, K, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, K, K, K, K, K]);
    }

    #[test]
    fn guard_keeps_the_punctuation_around_a_spoken_command() {
        let none = Label::Keep { punct: Punct::None, case: Case::Keep, brk: Break::None };
        let upper = Label::Keep { punct: Punct::None, case: Case::Upper, brk: Break::None };
        let words = ["Thanks,", "new", "line.", "Bye."];
        let mut labels = [none, upper, none, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, K, K, K]);
    }

    #[test]
    fn fillers_stay_when_asked() {
        let d = Label::Delete;
        let up = Label::Keep { punct: Punct::Keep, case: Case::Upper, brk: Break::None };
        let words = ["Um,", "you", "know,", "the", "the", "report."];
        let mut labels = [d, d, d, up, d, K];
        keep_fillers(&words, &mut labels);
        // The fillers come back; the repeated "the" still goes.
        assert_eq!(apply(&words, &labels), "Um, you know, the report.");
    }

    #[test]
    fn lowercases_a_small_word_left_capitalised_by_a_deleted_sentence() {
        let d = Label::Delete;
        let words = ["Send", "it", "to", "Alex.", "Sorry.", "To", "Jordan."];
        let mut labels = [K, K, d, d, d, K, K];
        mend_seams(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "Send it to Jordan.");
        // A name stays, and so does a word after kept text that ends a sentence.
        let words = ["Ask", "Alex.", "Sorry.", "Jordan."];
        let mut labels = [K, d, d, K];
        mend_seams(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "Ask Jordan.");
        let words = ["Done.", "Um.", "The", "end."];
        let mut labels = [K, d, K, K];
        mend_seams(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "Done. The end.");
    }

    #[test]
    fn a_repeat_with_a_filler_inside_it() {
        let d = Label::Delete;
        let words = ["I", "am", "uh", "am", "doing", "it."];
        let mut labels = [K, d, d, K, K, K];
        guard(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "I am doing it.");
    }

    #[test]
    fn two_correction_phrases_in_a_row() {
        let d = Label::Delete;
        // As Parakeet wrote "Send it to Alex, I mean, sorry, to Jordan".
        let words = ["Send", "it", "to", "Alex.", "I", "mean", "sorry", "to", "Jordan."];
        let mut labels = [K, K, d, d, d, d, d, K, K];
        guard(&words, &mut labels);
        assert!(acceptable(&words, &labels));
        assert_eq!(apply(&words, &labels), "Send it to Jordan.");
        // Without a correction phrase, a long deletion is still refused.
        let words = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine."];
        assert!(!acceptable(&words, &[K, K, d, d, d, d, d, K, K]));
    }

    fn guarded(words: &[&str], mut labels: Vec<Label>) -> String {
        guard(words, &mut labels);
        apply(words, &labels)
    }

    #[test]
    fn a_figure_is_never_taken_for_a_stutter() {
        let d = Label::Delete;
        // Real eval misses: years and zeros said twice.
        assert_eq!(guarded(&["the", "twenty", "twenty", "peak."], vec![K, d, K, K]), "the twenty twenty peak.");
        assert_eq!(guarded(&["in", "twenty", "twenty", "one."], vec![K, d, K, K]), "in twenty twenty one.");
        assert_eq!(guarded(&["fifty", "zero", "zero", "euro."], vec![K, d, K, K]), "fifty zero zero euro.");
        assert_eq!(guarded(&["in", "2020", "2020."], vec![K, d, K]), "in 2020 2020.");
        // "one" beside a number word is a figure.
        assert_eq!(guarded(&["one", "fifty", "one", "fifty."], vec![d, d, K, K]), "one fifty one fifty.");
        // Said again after a pause, a figure is a stutter.
        assert_eq!(guarded(&["Pick", "up", "2,", "2", "loaves."], vec![K, K, d, K, K]), "Pick up 2 loaves.");
        // A word for word repeat of other words still goes.
        assert_eq!(guarded(&["the", "the", "report."], vec![d, K, K]), "the report.");
    }

    #[test]
    fn a_list_of_figures_is_not_a_false_start() {
        let d = Label::Delete;
        let words = ["minus", "eighteen,", "then", "minus", "fifteen,", "then", "minus", "six."];
        assert_eq!(guarded(&words, vec![K, K, d, d, d, K, K, K]), "minus eighteen, then minus fifteen, then minus six.");
    }

    #[test]
    fn a_figure_goes_with_a_correction_phrase() {
        let d = Label::Delete;
        let words = ["at", "three,", "no", "wait,", "four."];
        assert_eq!(guarded(&words, vec![K, d, d, d, K]), "at four.");
        let words = ["page", "twenty", "one,", "sorry,", "twenty", "two."];
        assert_eq!(guarded(&words, vec![K, d, d, d, K, K]), "page twenty two.");
        let words = ["for", "four,", "no,", "five", "people."];
        assert_eq!(guarded(&words, vec![K, d, d, K, K]), "for five people.");
        let words = ["is", "50,", "wait,", "45", "dollars."];
        assert_eq!(guarded(&words, vec![K, d, d, K, K]), "is 45 dollars.");
    }

    #[test]
    fn one_as_a_pronoun_is_not_a_figure() {
        let d = Label::Delete;
        let words = ["the", "red", "one,", "sorry,", "the", "blue", "one."];
        assert_eq!(guarded(&words, vec![d, d, d, d, K, K, K]), "the blue one.");
        let words = ["the", "one,", "the", "one", "with", "stripes."];
        assert_eq!(guarded(&words, vec![d, d, K, K, K, K]), "the one with stripes.");
        // "oh" on its own is an exclamation.
        let words = ["Oh,", "oh,", "right."];
        assert_eq!(guarded(&words, vec![d, K, K]), "oh, right.");
    }

    #[test]
    fn refuses_to_gut_a_line() {
        let d = Label::Delete;
        let words = ["one", "two", "three", "four", "five"];
        assert!(acceptable(&words, &[d, d, d, K, K]));
        let long = ["w"; 10];
        assert!(!acceptable(&long, &[d, d, d, d, d, d, K, K, K, K]));
        assert!(acceptable(&["Tuesday.", "No", "wait.", "Thursday."], &[d, d, d, K]));
        assert!(!acceptable(&["Um."], &[d]));
        assert!(acceptable(&["the", "the", "end."], &[d, K, K]));
    }

    fn brk(b: Break) -> Label {
        Label::Keep { punct: Punct::Keep, case: Case::Keep, brk: b }
    }
    const P: Label = Label::Keep { punct: Punct::Keep, case: Case::Keep, brk: Break::Paragraph };
    const B: Label = Label::Keep { punct: Punct::Keep, case: Case::Keep, brk: Break::Bullet };
    const N: Label = Label::Keep { punct: Punct::Keep, case: Case::Keep, brk: Break::Numbered };

    #[test]
    fn parses_tidy_v3_labels_with_a_break() {
        assert_eq!(Label::parse("K|keep|keep|none"), Some(K));
        assert_eq!(Label::parse("K|keep|keep|para"), Some(P));
        assert_eq!(Label::parse("K|keep|keep|bullet"), Some(B));
        assert_eq!(
            Label::parse("K|.|upper|num"),
            Some(Label::Keep { punct: Punct::Set('.'), case: Case::Upper, brk: Break::Numbered })
        );
        assert_eq!(Label::parse("K|keep|keep|table"), None);
        assert_eq!(Label::parse("K|keep|keep|none|x"), None);
    }

    #[test]
    fn breaks_only_when_sure() {
        let labels = [Label::Delete, K, P, brk(Break::Paragraph)];
        // Paragraph labels at about 0.69 together: no break, the best keep without one.
        assert_eq!(pick(&[0.0, 1.0, 2.0, 0.0], &labels), 1);
        // Paragraph labels at about 0.89 together: the likelier of them.
        assert_eq!(pick(&[0.0, 0.0, 2.5, 1.5], &labels), 2);
        // Tidy v2 labels pick as before.
        assert_eq!(pick(&[0.0, 1.0], &[Label::Delete, K]), 1);
    }

    #[test]
    fn a_list_needs_two_items() {
        let words = ["first", "time", "I", "saw", "it."];
        let mut labels = [B, K, K, K, K];
        guard(&words, &mut labels);
        assert_eq!(labels, [K; 5]);
        // Two items stay a list; one of another kind, or after a blank line, does not.
        let words = ["Buy", "milk", "eggs", "Then", "call", "Sam", "Jo"];
        let mut labels = [K, B, B, P, N, K, B];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, B, B, P, K, K, K]);
        let words = ["one", "two", "three", "four"];
        let mut labels = [N, K, N, N];
        guard(&words, &mut labels);
        assert_eq!(labels, [N, K, N, N]);
    }

    #[test]
    fn no_blank_line_before_the_first_word() {
        let d = Label::Delete;
        let words = ["Um,", "hello", "there.", "Bye."];
        let mut labels = [d, P, K, P];
        guard(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "hello there.\n\nBye.");
    }

    #[test]
    fn renders_paragraphs_and_lists() {
        let words = ["Hi", "all.", "Bring", "milk", "eggs", "bread.", "Steps", "plan", "build", "ship", "Thanks."];
        let labels = [K, K, P, B, B, B, P, N, N, N, P];
        assert_eq!(
            apply(&words, &labels),
            "Hi all.\n\nBring\n- milk\n- eggs\n- bread.\n\nSteps\n1. plan\n2. build\n3. ship\n\nThanks."
        );
        // A list at the start, and numbering from 1 again after another break.
        let words = ["a", "b", "c", "d", "e", "f"];
        assert_eq!(apply(&words, &[N, N, B, B, N, N]), "1. a\n2. b\n- c\n- d\n1. e\n2. f");
        assert_eq!(apply(&words[..2], &[B, B]), "- a\n- b");
    }

    #[test]
    fn spoken_commands_take_no_break() {
        let words = ["Milk,", "new", "line,", "eggs."];
        let mut labels = [K, B, B, B];
        guard(&words, &mut labels);
        assert_eq!(labels, [K, K, K, K]);
    }

    #[test]
    fn a_put_back_word_starts_the_item() {
        let d = Label::Delete;
        // A filler the user keeps comes back at the start of the item.
        let words = ["Buy", "milk,", "um,", "eggs."];
        let mut labels = [K, B, d, B];
        keep_fillers(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "Buy\n- milk,\n- um, eggs.");
    }

    #[test]
    fn plain_text_gets_no_structure() {
        let words = ["Notes", "fix", "tests", "push."];
        let mut labels = [K, B, B, P];
        strip_breaks(&mut labels);
        guard(&words, &mut labels);
        assert_eq!(apply(&words, &labels), "Notes fix tests push.");
    }
}
