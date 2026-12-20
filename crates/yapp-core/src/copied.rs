//! Names in copied text, to steer the decoder toward them for a short while
//! ([`crate::bias`]): paste a colleague's name into a chat, then dictate about
//! them, and the name comes out spelled right. Only words written as names
//! count, since common words gain nothing from steering and every extra
//! phrase is a chance to write a listed word over a said one.
//!
//! Kept in memory only; nothing here is written down or logged.

use std::collections::HashSet;
use std::sync::OnceLock;

/// Copies longer than this are documents or code, not a name about to be
/// said, and give nothing.
pub const MAX_CHARS: usize = 5_000;
/// Most phrases taken from one copy, first seen first.
pub const MAX_PHRASES: usize = 20;
/// Most words in one phrase: "Patek Philippe", "Grand Prix of Geneva" is cut.
const MAX_PHRASE_WORDS: usize = 3;
/// A copy of this many words or fewer is a name or a title, so a capital at
/// its start counts too.
const SHORT_COPY: usize = 6;

/// What makes a word a name: a capital inside a sentence ("Tiffany"),
/// capitals inside the word ("OpenAI", "iPhone") or an acronym ("SMB").
fn named(word: &str, sentence_start: bool) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else { return false };
    let rest_upper = chars.clone().any(char::is_uppercase);
    let rest_lower = chars.any(char::is_lowercase);
    match (first.is_uppercase(), rest_upper, rest_lower) {
        (true, true, false) => (2..=6).contains(&word.chars().count()),
        (_, true, true) => true,
        (true, false, _) => !sentence_start,
        _ => false,
    }
}

/// A word made of letters, with an inner apostrophe or hyphen at most:
/// "O'Neil", "Jean-Luc". Digits, paths, mail addresses and links are not.
fn plain_word(w: &str) -> bool {
    let n = w.chars().count();
    (2..=24).contains(&n)
        && w.chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'))
        && w.starts_with(char::is_alphabetic)
        && w.ends_with(char::is_alphabetic)
}

/// Words always written with a capital that the model already knows: steering
/// toward them only risks a said word ("Q three" became "Q Thursday" after a
/// copied email named Thursday).
const NOT_NAMES: [&str; 22] = [
    "I", "I'm", "I'll", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday", "January",
    "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];

/// Words people write in lowercase, one per line: those said at least five
/// times in lowercase, and at least half as often as with a capital, in the
/// tidy model's training text (from SODA, CC BY 4.0). A copied "Windows" or
/// "Install" is one of these, so steering would only recase a said word.
static COMMON: &str = include_str!("common_words.txt");

pub(crate) fn common(word: &str) -> bool {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| COMMON.lines().collect()).contains(word.to_lowercase().as_str())
}

/// A phrase worth steering toward: not only common words, unless one is
/// written as no common word is ("OpenAI", "SMB").
fn worth_it(run: &[&str]) -> bool {
    run.iter().any(|w| !common(w) || w.chars().skip(1).any(char::is_uppercase))
}

/// The phrases to steer toward from a copy: names, with up to
/// [`MAX_PHRASE_WORDS`] in a row kept together, at most [`MAX_PHRASES`].
/// Nothing for a long copy, or for one in capitals throughout, where case
/// says nothing.
pub fn phrases(text: &str) -> Vec<String> {
    if text.chars().count() > MAX_CHARS {
        return Vec::new();
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let wordy: Vec<&&str> = tokens.iter().filter(|w| w.chars().filter(|c| c.is_alphabetic()).count() > 1).collect();
    let words = wordy.len();
    let shouted = wordy.iter().filter(|w| !w.chars().any(char::is_lowercase)).count();
    if words == 0 || shouted * 2 > words && words > SHORT_COPY {
        return Vec::new();
    }
    let short = tokens.len() <= SHORT_COPY;

    let mut out: Vec<String> = Vec::new();
    let mut run: Vec<&str> = Vec::new();
    let flush = |run: &mut Vec<&str>, out: &mut Vec<String>| {
        if !run.is_empty() && worth_it(run) {
            let phrase = run.join(" ");
            if !out.contains(&phrase) {
                out.push(phrase);
            }
        }
        run.clear();
    };
    let mut sentence_start = true;
    // Each line starts a sentence: a heading or a list item has no full stop.
    let line_starts: HashSet<usize> = text
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(|w| w.as_ptr() as usize))
        .collect();
    for tok in tokens {
        if line_starts.contains(&(tok.as_ptr() as usize)) {
            flush(&mut run, &mut out);
            sentence_start = true;
        }
        let lead = tok.find(char::is_alphanumeric).unwrap_or(tok.len());
        let core = tok[lead..].trim_end_matches(|c: char| !c.is_alphanumeric());
        let trail = &tok[lead + core.len()..];
        let core = core.trim_end_matches(['\'', '’']).trim_end_matches("'s").trim_end_matches("’s");
        // "COVID-19" is the name "COVID" and a number.
        let core = match core.rsplit_once('-') {
            Some((name, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => name,
            _ => core,
        };
        let is_name = plain_word(core) && !NOT_NAMES.contains(&core) && named(core, sentence_start && !short);
        if is_name && run.len() < MAX_PHRASE_WORDS {
            run.push(core);
        } else {
            flush(&mut run, &mut out);
            if is_name {
                run.push(core);
            }
        }
        // Punctuation after a word ends the phrase: "Alex, Sam" is two.
        if !trail.is_empty() || lead > 0 {
            flush(&mut run, &mut out);
        }
        // A bullet or a heading mark ("-", "#") leaves the sentence start.
        if !core.is_empty() {
            sentence_start = trail.contains(['.', '?', '!', ':']);
        }
        if out.len() >= MAX_PHRASES {
            break;
        }
    }
    flush(&mut run, &mut out);
    out.truncate(MAX_PHRASES);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_names_written_inside_a_sentence() {
        assert_eq!(
            phrases("Hi team, Tiffany will join the call with Patek Philippe on Monday."),
            ["Tiffany", "Patek Philippe"]
        );
        assert_eq!(phrases("We moved the app to OpenAI and iPhone builds."), ["OpenAI", "iPhone"]);
        assert_eq!(phrases("The SMB segment grew, and ACV is up."), ["SMB", "ACV"]);
    }

    #[test]
    fn a_short_copy_is_a_name_or_a_title() {
        assert_eq!(phrases("Thandiwe Newton"), ["Thandiwe Newton"]);
        assert_eq!(phrases("Siobhan"), ["Siobhan"]);
        assert_eq!(phrases("thanks"), Vec::<String>::new());
    }

    #[test]
    fn skips_sentence_starts_and_plain_words() {
        assert_eq!(phrases("Please send it today. Thanks for the help. I'm out."), Vec::<String>::new());
    }

    #[test]
    fn skips_what_is_not_a_word() {
        let copy = "see https://example.com/Path or mail Bob.Smith@corp.com, key AKIA9XYZ and C:\\Users\\Ann and v2Beta";
        assert_eq!(phrases(copy), Vec::<String>::new());
    }

    #[test]
    fn splits_names_at_punctuation_and_caps_their_length() {
        assert_eq!(phrases("ask Alex, Sam and Jordan"), ["Alex", "Sam", "Jordan"]);
        assert_eq!(phrases("at the Grand Prix Of Geneva Awards today"), ["Grand Prix Of", "Geneva Awards"]);
        assert_eq!(phrases("ask Alex's team"), ["Alex"]);
    }

    #[test]
    fn skips_common_words_written_with_a_capital() {
        assert_eq!(phrases("Open the Windows Settings and the Applications folder."), Vec::<String>::new());
        assert_eq!(phrases("We use React and Bun, then ship to Parakeet users."), ["Parakeet"]);
        assert_eq!(phrases("at the Grand Prix with the Watch Prize"), ["Grand Prix"]);
        assert_eq!(phrases("below the COVID-19 peak"), ["COVID"]);
    }

    #[test]
    fn a_line_starts_a_sentence() {
        let readme = "# Yapp\n\nPush-to-talk speech to text.\n\n## Install\n\n- Download the app\n- Ask Siobhan for access\nRelease The build";
        assert_eq!(phrases(readme), ["Siobhan"]);
    }

    #[test]
    fn gives_nothing_for_long_or_shouted_copies() {
        let long = "Tiffany said hi. ".repeat(400);
        assert!(phrases(&long).is_empty());
        assert!(phrases("WE ARE GONNA MEET UP WITH THE TEAM TOMORROW").is_empty());
    }

    #[test]
    fn keeps_at_most_twenty() {
        let many: String = (0..40).map(|i| format!("met Name{} today. ", "abcdefghijklmnopqrstuvwxyzabcdefghijklmn".chars().nth(i).unwrap())).collect();
        let many = many.replace("Name", "Na");
        assert_eq!(phrases(&many).len(), MAX_PHRASES);
    }
}
