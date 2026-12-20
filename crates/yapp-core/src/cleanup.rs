//! Clean dictation: drops filler words and acts on a few spoken commands
//! ("new line", "new paragraph", "scratch that"), on the transcript alone.
//! A command is said on its own, with a short pause around it, which the model
//! writes as punctuation. The same words inside a sentence stay as text.
//! "press enter" and "press tab" are commands only as the last thing said: they
//! are taken out of the text and handed to the caller as a [`KeyAction`].
//! English only.

/// A key the dictation asked for by ending with "press enter" or "press tab".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    Enter,
    Tab,
}

/// One word of the transcript, split into the punctuation around its letters.
#[derive(Clone)]
struct Word {
    lead: String,
    core: String,
    trail: String,
}

impl Word {
    fn parse(token: &str) -> Self {
        let is_core = |c: char| c.is_alphanumeric();
        match (token.find(is_core), token.rfind(is_core)) {
            (Some(start), Some(last)) => {
                let end = last + token[last..].chars().next().map_or(0, char::len_utf8);
                Self { lead: token[..start].into(), core: token[start..end].into(), trail: token[end..].into() }
            }
            _ => Self { lead: token.into(), core: String::new(), trail: String::new() },
        }
    }

    fn lower(&self) -> String {
        self.core.to_lowercase()
    }

    fn ends_sentence(&self) -> bool {
        self.trail.trim_end_matches(['"', '\'', ')', ']', '”', '’']).ends_with(['.', '?', '!'])
    }

    /// Whether punctuation after the word marks a pause.
    fn ends_with_pause(&self) -> bool {
        self.trail.trim_end_matches(['"', '\'', ')', ']', '”', '’']).ends_with([',', '.', '?', '!', ';', ':'])
    }

    fn capitalise(&mut self) {
        let mut chars = self.core.chars();
        if let Some(first) = chars.next() {
            self.core = first.to_uppercase().chain(chars).collect();
        }
    }

    fn text(&self) -> String {
        format!("{}{}{}", self.lead, self.core, self.trail)
    }
}

enum Item {
    Word(Word),
    /// This many line breaks.
    Break(usize),
}

/// Whether `w` is a filler: um, uh, er, erm, ah, hmm, mm, with any repeated letters.
pub(crate) fn is_filler(w: &str) -> bool {
    let mut runs: Vec<char> = w.chars().collect();
    runs.dedup();
    let runs: String = runs.into_iter().collect();
    // "err" is a word ("to err is human"); "er" and "errr" are sounds.
    matches!(runs.as_str(), "um" | "uh" | "er" | "erm" | "ah" | "hm" | "mm" | "m")
        && (runs != "m" || w.len() > 1)
        && w != "err"
}

/// The words of `text`, the line breaks before each word, and the line
/// breaks after the last. Breaks come from earlier stages (Tidy's paragraphs
/// and lists) and are kept as they are.
fn split(text: &str) -> (Vec<Word>, Vec<usize>, usize) {
    let mut words = Vec::new();
    let mut breaks = Vec::new();
    let mut newlines = 0;
    for piece in text.split(' ') {
        for (k, line) in piece.split('\n').enumerate() {
            newlines += usize::from(k > 0);
            for token in line.split_whitespace() {
                words.push(Word::parse(token));
                breaks.push(newlines);
                newlines = 0;
            }
        }
    }
    (words, breaks, newlines)
}

/// Adds `n` line breaks after the text so far, joined to any breaks already there.
fn push_breaks(out: &mut Vec<Item>, n: usize) {
    if n == 0 {
        return;
    }
    match out.last_mut() {
        Some(Item::Break(m)) => *m += n,
        _ => out.push(Item::Break(n)),
    }
}

/// True when text so far ends a sentence or opens a `- ` list item, so the
/// next word starts a new one. A numbered item's `1.` ends a sentence already.
fn at_sentence_start(out: &[Item]) -> bool {
    match out.last() {
        None | Some(Item::Break(_)) => true,
        Some(Item::Word(w)) => w.ends_sentence() || w.text() == "-",
    }
}

/// Whether the two-word command at `words[i]` is set off from the speech around
/// it: a pause, a line break or nothing before it, and the same after it.
fn stands_alone(words: &[Word], breaks: &[usize], i: usize, out: &[Item]) -> bool {
    // `out` too, because a removed filler may sit between the pause and the command.
    let before = match out.last() {
        None | Some(Item::Break(_)) => true,
        Some(Item::Word(w)) => w.ends_with_pause() || words[i - 1].ends_with_pause(),
    };
    let after = i + 2 == words.len() || words[i + 1].ends_with_pause() || breaks[i + 2] > 0;
    before && after
}

/// Deletes the sentence before the command: back to the previous `.`, `?`, `!`,
/// line break or the start of the text.
fn scratch(out: &mut Vec<Item>) {
    if let Some(Item::Word(_)) = out.last() {
        out.pop();
        while let Some(Item::Word(w)) = out.last() {
            if w.ends_sentence() {
                break;
            }
            out.pop();
        }
    }
}

/// Drops the pause punctuation left before a command that was taken out.
fn trim_pause(out: &mut [Item]) {
    if let Some(Item::Word(prev)) = out.last_mut() {
        prev.trail = prev.trail.trim_end_matches([',', ';', ':']).to_string();
    }
}

/// Returns `text` with filler words removed (`remove_fillers`) and spoken
/// commands acted on (`spoken_commands`). Text with nothing to clean comes back
/// unchanged. The result may be empty, for example after "scratch that".
pub fn clean(text: &str, remove_fillers: bool, spoken_commands: bool) -> String {
    clean_with_action(text, remove_fillers, spoken_commands).0
}

/// Like [`clean`], and also returns the key the text asked for at its end
/// (only with `spoken_commands`). The phrase is not part of the returned text.
pub fn clean_with_action(text: &str, remove_fillers: bool, spoken_commands: bool) -> (String, Option<KeyAction>) {
    if !remove_fillers && !spoken_commands {
        return (text.to_string(), None);
    }
    let (words, breaks, trailing) = split(text);
    let mut out: Vec<Item> = Vec::new();
    let mut changed = false;
    let mut action = None;
    let mut capitalise_next = false;
    let mut i = 0;
    while i < words.len() {
        push_breaks(&mut out, breaks[i]);
        let w = &words[i];
        let lower = w.lower();

        if remove_fillers && is_filler(&lower) {
            changed = true;
            if at_sentence_start(&out) {
                capitalise_next = true;
            } else if w.ends_sentence() {
                // "went um." keeps its full stop.
                if let Some(Item::Word(prev)) = out.last_mut() {
                    prev.trail = w.trail.clone();
                    capitalise_next = true;
                }
            }
            i += 1;
            continue;
        }

        if spoken_commands && w.trail.is_empty() {
            let next = words.get(i + 1).filter(|n| n.lead.is_empty() && breaks[i + 1] == 0).map(Word::lower);
            let key = match (lower.as_str(), next.as_deref()) {
                ("press", Some("enter")) => Some(KeyAction::Enter),
                ("press", Some("tab")) => Some(KeyAction::Tab),
                _ => None,
            };
            if key.is_some() && i + 2 == words.len() && stands_alone(&words, &breaks, i, &out) {
                changed = true;
                action = key;
                trim_pause(&mut out);
                break;
            }
            let command = match (lower.as_str(), next.as_deref()) {
                ("new", Some("line")) => Some(1),
                ("new", Some("paragraph")) => Some(2),
                ("scratch", Some("that")) => Some(0),
                _ => None,
            };
            if let Some(lines) = command.filter(|_| stands_alone(&words, &breaks, i, &out)) {
                changed = true;
                i += 2;
                capitalise_next = true;
                if lines == 0 {
                    scratch(&mut out);
                } else {
                    trim_pause(&mut out);
                    push_breaks(&mut out, lines);
                }
                continue;
            }
        }

        let mut word = w.clone();
        if capitalise_next {
            word.capitalise();
            capitalise_next = false;
        }
        out.push(Item::Word(word));
        i += 1;
    }
    if action.is_none() {
        push_breaks(&mut out, trailing);
    }
    if !changed {
        return (text.to_string(), None);
    }

    let mut result = String::new();
    let mut after_word = false;
    for item in &out {
        match item {
            Item::Word(w) => {
                if after_word {
                    result.push(' ');
                }
                result.push_str(&w.text());
                after_word = true;
            }
            Item::Break(n) => {
                result.push_str(&"\n".repeat(*n));
                after_word = false;
            }
        }
    }
    (result, action)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn err_is_a_word() {
        assert_eq!(clean("To err is human.", true, false), "To err is human.");
        assert_eq!(clean("Er, we left.", true, false), "We left.");
    }

    fn both(t: &str) -> String {
        clean(t, true, true)
    }

    #[test]
    fn removes_each_filler_with_its_punctuation() {
        for f in ["um", "uh", "er", "erm", "ah", "hmm", "mm", "umm", "uhh", "Hmmm", "UM"] {
            assert_eq!(both(&format!("I think, {f}, we should go")), "I think, we should go", "{f}");
        }
    }

    #[test]
    fn keeps_words_that_only_contain_a_filler() {
        let t = "The umbrella is ahead of the errand, and mom said hm";
        assert_eq!(clean("Take the umbrella, ahead of the errand. Mommy", true, true), "Take the umbrella, ahead of the errand. Mommy");
        assert_eq!(both(t), "The umbrella is ahead of the errand, and mom said");
        assert_eq!(both("I like it, you know, so yes"), "I like it, you know, so yes");
    }

    #[test]
    fn fixes_seams_and_capitalises_after_a_removed_filler() {
        assert_eq!(both("Um, hello there"), "Hello there");
        assert_eq!(both("I went home. Uh, we stayed."), "I went home. We stayed.");
        assert_eq!(both("We left um."), "We left.");
        assert_eq!(both("Well, um, okay"), "Well, okay");
        assert_eq!(both("Um."), "");
    }

    #[test]
    fn new_line_and_new_paragraph_with_parakeet_punctuation() {
        assert_eq!(both("Hello. New line. Thanks."), "Hello.\nThanks.");
        assert_eq!(both("Hello, new paragraph, thanks for that."), "Hello\n\nThanks for that.");
        assert_eq!(both("Hello. New paragraph. new line. Bye."), "Hello.\n\n\nBye.");
    }

    #[test]
    fn commands_at_the_start_and_end() {
        assert_eq!(both("New line. Thanks."), "\nThanks.");
        assert_eq!(both("Thanks. New paragraph."), "Thanks.\n\n");
    }

    #[test]
    fn commands_need_the_whole_phrase() {
        assert_eq!(both("I bought a new linen shirt and a news paragraph"), "I bought a new linen shirt and a news paragraph");
    }

    #[test]
    fn commands_inside_a_sentence_stay_as_text() {
        for t in [
            "Apple announced a new line of laptops today.",
            "I really need to scratch that itch.",
            "We met last week. You should scratch that off the list.",
            "Write a new paragraph about dogs.",
        ] {
            assert_eq!(both(t), t);
        }
    }

    fn keys(t: &str) -> (String, Option<KeyAction>) {
        clean_with_action(t, true, true)
    }

    #[test]
    fn key_phrase_at_the_end_becomes_an_action() {
        use KeyAction::{Enter, Tab};
        assert_eq!(keys("Sounds good. Press enter."), ("Sounds good.".into(), Some(Enter)));
        assert_eq!(keys("git status, press Enter"), ("git status".into(), Some(Enter)));
        assert_eq!(keys("First name; press tab!"), ("First name".into(), Some(Tab)));
        assert_eq!(keys("Done. New line. Press enter."), ("Done.\n".into(), Some(Enter)));
        assert_eq!(keys("Press enter."), (String::new(), Some(Enter)));
    }

    #[test]
    fn key_phrase_elsewhere_stays_as_text() {
        for t in [
            "Press enter to continue.",
            "You press enter twice.",
            "Then you press enter.",
            "Wait. Press enter. Then wait.",
            "Press, enter.",
        ] {
            assert_eq!(keys(t), (t.into(), None));
        }
    }

    #[test]
    fn only_the_last_key_phrase_is_an_action() {
        assert_eq!(keys("Bob. Press tab. Press enter."), ("Bob. Press tab.".into(), Some(KeyAction::Enter)));
    }

    #[test]
    fn no_key_action_with_commands_off() {
        let t = "Sounds good. Press enter.";
        assert_eq!(clean_with_action(t, true, false), (t.into(), None));
    }

    #[test]
    fn scratch_that_deletes_the_sentence_before_it() {
        assert_eq!(both("I went home. I was tired. Scratch that. I stayed."), "I went home. I stayed.");
        assert_eq!(both("I went home, scratch that, I stayed."), "I stayed.");
        assert_eq!(both("First line. New line. Second one. Scratch that. Third."), "First line.\nThird.");
        assert_eq!(both("Hello world. Scratch that."), "");
    }

    #[test]
    fn next_sentence_starts_with_a_capital() {
        // After a removed leading filler.
        assert_eq!(both("Um, so we should go."), "So we should go.");
        assert_eq!(both("Uh, um, so we should go."), "So we should go.");
        // After scratch that, with and without Parakeet's capital.
        assert_eq!(both("I left. We should go. Scratch that. we should stay."), "I left. We should stay.");
        assert_eq!(both("We should go, scratch that, we should stay."), "We should stay.");
        // After new line and new paragraph, also when a filler follows.
        assert_eq!(both("Hello, new line, thanks."), "Hello\nThanks.");
        assert_eq!(both("Hello. New paragraph, um, thanks."), "Hello.\n\nThanks.");
        // What Parakeet wrote for the fixture WAV.
        assert_eq!(
            both("Um, so we should go home. Scratch that. We should stay, new paragraph. Thanks."),
            "We should stay\n\nThanks."
        );
    }

    #[test]
    fn each_flag_off_leaves_its_part() {
        assert_eq!(clean("Um, hello. New line. Bye.", false, true), "Um, hello.\nBye.");
        assert_eq!(clean("Um, hello. New line. Bye.", true, false), "Hello. New line. Bye.");
        assert_eq!(clean("Um, new line", false, false), "Um, new line");
    }

    #[test]
    fn text_with_nothing_to_clean_is_unchanged() {
        assert_eq!(both("Nothing   to clean here.\n"), "Nothing   to clean here.\n");
    }

    #[test]
    fn keeps_tidys_paragraphs_and_lists() {
        // Filler removal used to join everything onto one line.
        assert_eq!(both("Hi all.\n\nUm, see you there."), "Hi all.\n\nSee you there.");
        assert_eq!(both("Bring\n- um milk\n- eggs, uh, bread"), "Bring\n- Milk\n- eggs, bread");
        assert_eq!(both("Steps:\n1. plan\n2. uh build\n3. ship"), "Steps:\n1. plan\n2. Build\n3. ship");
        // Commands and the key action work as before around them.
        assert_eq!(keys("Bring\n- milk\n- eggs. Press enter."), ("Bring\n- milk\n- eggs.".into(), Some(KeyAction::Enter)));
        assert_eq!(both("Bring\n- milk\n- eggs. New paragraph. Thanks."), "Bring\n- milk\n- eggs.\n\nThanks.");
        assert_eq!(both("Done.\n\nCall Sam. Scratch that. Call Jo."), "Done.\n\nCall Jo.");
    }
}
