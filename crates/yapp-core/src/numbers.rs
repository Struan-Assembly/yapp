//! Spoken numbers to digits, only where the reading is unambiguous: percents
//! ("eleven percent" → "11%"), years ("twenty nineteen" → "2019"), codes
//! ("Q four" → "Q4"), decimals ("two point five" → "2.5") and numbers of two
//! or more words from 10 up ("seventy five" → "75", "ninety four million" →
//! "94 million"). Everything else stays as words: "one of them", "ten times
//! better", "three thirty", "one two three". A wrong number is worse than a
//! number left in words, so anything that does not parse as a whole is left
//! alone.

const UNITS: [&str; 10] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];
const TEENS: [&str; 10] =
    ["ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
const TENS: [&str; 8] = ["twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const SCALES: [(&str, u64); 4] =
    [("thousand", 1_000), ("million", 1_000_000), ("billion", 1_000_000_000), ("trillion", 1_000_000_000_000)];

fn unit(w: &str) -> Option<u64> {
    UNITS.iter().position(|u| *u == w).map(|i| i as u64)
}

fn number_word(w: &str) -> bool {
    unit(w).is_some() || TEENS.contains(&w) || TENS.contains(&w) || w == "hundred" || scale(w).is_some()
}

fn scale(w: &str) -> Option<u64> {
    SCALES.iter().find(|s| s.0 == w).map(|s| s.1)
}

fn scale_name(v: u64) -> Option<&'static str> {
    SCALES.iter().find(|s| s.1 == v && v >= 1_000_000).map(|s| s.0)
}

/// 1 to 99 from "seven", "seventeen", "seventy" or "seventy seven": the value
/// and the words used.
fn below100(ws: &[&str], i: usize) -> Option<(u64, usize)> {
    let w = *ws.get(i)?;
    if let Some(t) = TEENS.iter().position(|t| *t == w) {
        return Some((10 + t as u64, 1));
    }
    if let Some(t) = TENS.iter().position(|t| *t == w) {
        let v = 20 + 10 * t as u64;
        return match ws.get(i + 1).and_then(|n| unit(n)) {
            Some(u) if u > 0 => Some((v + u, 2)),
            _ => Some((v, 1)),
        };
    }
    unit(w).filter(|u| *u > 0).map(|u| (u, 1))
}

/// 1 to 999: "four", "four hundred", "four hundred and twelve".
fn below1000(ws: &[&str], i: usize) -> Option<(u64, usize)> {
    if let (Some(u), Some(&"hundred")) = (ws.get(i).and_then(|w| unit(w)), ws.get(i + 1)) {
        if u > 0 {
            let and = usize::from(ws.get(i + 2) == Some(&"and"));
            return match below100(ws, i + 2 + and) {
                Some((v, n)) => Some((u * 100 + v, 2 + and + n)),
                None => Some((u * 100, 2)),
            };
        }
    }
    below100(ws, i)
}

/// A whole number from `ws[i]`: its value, the words used, and the largest
/// scale word in it when everything below that scale is zero ("ninety four
/// million").
struct Cardinal {
    value: u64,
    used: usize,
    round_scale: Option<u64>,
}

fn cardinal(ws: &[&str], i: usize) -> Option<Cardinal> {
    let (mut total, mut j, mut limit) = (0u64, i, u64::MAX);
    let mut first_scale = None;
    loop {
        let start = j;
        if j > i && ws.get(j) == Some(&"and") {
            j += 1;
        }
        let Some((g, n)) = below1000(ws, j) else {
            j = start;
            break;
        };
        j += n;
        match ws.get(j).and_then(|w| scale(w)) {
            Some(s) if s < limit => {
                total += g * s;
                limit = s;
                first_scale = first_scale.or(Some(s));
                j += 1;
            }
            _ => {
                total += g;
                break;
            }
        }
    }
    let round_scale = first_scale.filter(|s| total % s == 0);
    (j > i).then_some(Cardinal { value: total, used: j - i, round_scale })
}

/// "twenty nineteen", "nineteen eighty four", "twenty oh five".
fn year(ws: &[&str]) -> Option<u64> {
    let century = match *ws.first()? {
        "nineteen" => 19,
        "twenty" => 20,
        _ => return None,
    };
    if ws.get(1) == Some(&"oh") && ws.len() == 3 {
        return unit(ws[2]).filter(|u| *u > 0).map(|u| century * 100 + u);
    }
    match below100(ws, 1) {
        Some((v, n)) if v >= 10 && 1 + n == ws.len() => Some(century * 100 + v),
        _ => None,
    }
}

/// 1234567 as "1,234,567". Under 10,000 there is no comma, so "two
/// thousand and five" reads as the year it usually is: "2005".
fn grouped(v: u64) -> String {
    let s = v.to_string();
    if v < 10_000 {
        return s;
    }
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What one run of number words becomes, or None to leave it as words.
/// `percentage` is true when "percentage" follows the run.
fn written(ws: &[&str], prev: Option<&str>, percentage: bool) -> Option<String> {
    if let Some(y) = year(ws) {
        return Some(y.to_string());
    }
    let c = cardinal(ws, 0)?;
    let mut j = c.used;
    let mut decimals = String::new();
    if ws.get(j) == Some(&"point") {
        let digits: Vec<u64> =
            ws[j + 1..].iter().map_while(|w| if *w == "oh" { Some(0) } else { unit(w) }).collect();
        if !digits.is_empty() {
            decimals = digits.iter().map(u64::to_string).collect();
            j += 1 + digits.len();
        }
    }
    let mut scale_word = None;
    if !decimals.is_empty() {
        if let Some(name) = ws.get(j).filter(|w| scale(w).is_some_and(|s| s >= 1_000_000)) {
            scale_word = Some(*name);
            j += 1;
        }
    }
    let percent = match (ws.get(j), ws.get(j + 1)) {
        (Some(&"percent"), _) => 1,
        (Some(&"per"), Some(&"cent")) => 2,
        _ => 0,
    };
    j += percent;
    if j != ws.len() {
        return None;
    }
    // "at one point five of us left" is a moment, not 1.5.
    if !decimals.is_empty() && c.value == 1 && c.used == 1 && prev == Some("at") {
        return None;
    }
    let words = ws[..c.used].iter().filter(|w| **w != "and").count();
    if percent == 0 && decimals.is_empty() && !percentage && (words < 2 || c.value < 10) {
        return None;
    }
    let mut out = match (c.round_scale.and_then(scale_name), decimals.is_empty()) {
        (Some(name), true) => format!("{} {name}", grouped(c.value / scale(name)?)),
        _ if !decimals.is_empty() => format!("{}.{decimals}", grouped(c.value)),
        _ => grouped(c.value),
    };
    if let Some(name) = scale_word {
        out = format!("{out} {name}");
    }
    if percent > 0 {
        out.push('%');
    }
    Some(out)
}

/// One whitespace token, split into leading punctuation, the word and
/// trailing punctuation, by byte range.
struct Token {
    start: usize,
    end: usize,
    lead: usize,
    trail: usize,
}

fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut start = None;
    let mut push = |s: usize, e: usize| {
        let t = &text[s..e];
        let lead = t.find(char::is_alphanumeric).unwrap_or(t.len());
        let trail = t.len() - t.rfind(char::is_alphanumeric).map_or(t.len(), |i| i + t[i..].chars().next().map_or(0, char::len_utf8));
        out.push(Token { start: s, end: e, lead, trail: trail.min(t.len() - lead) });
    };
    for (i, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                push(s, i);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        push(s, text.len());
    }
    out
}

/// Words that may sit inside a run of number words.
fn run_word(w: &str) -> bool {
    number_word(w) || matches!(w, "and" | "point" | "percent" | "per" | "cent" | "oh")
}

/// Writes unambiguous spoken numbers as digits. Words inside a match of any
/// `protected` phrase (vocabulary rules' heard phrases) are left alone, so
/// those rules still match.
pub fn convert(text: &str, protected: &[String]) -> String {
    let toks = tokens(text);
    let core = |t: &Token| &text[t.start + t.lead..t.end - t.trail];
    let lower: Vec<String> = toks.iter().map(|t| core(t).to_lowercase()).collect();

    let mut guarded = vec![false; toks.len()];
    for phrase in protected {
        let key: Vec<String> = phrase
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
            .filter(|w| !w.is_empty())
            .collect();
        if key.is_empty() {
            continue;
        }
        for s in 0..toks.len().saturating_sub(key.len() - 1) {
            if lower[s..s + key.len()] == key[..] {
                guarded[s..s + key.len()].iter_mut().for_each(|g| *g = true);
            }
        }
    }
    // Each token's words: "twenty-one" is two. A token with any other word
    // in it ("twenty-one-year-old") has none.
    let parts: Vec<Vec<&str>> = lower
        .iter()
        .map(|w| {
            let ps: Vec<&str> = w.split('-').collect();
            if ps.iter().all(|p| run_word(p)) { ps } else { Vec::new() }
        })
        .collect();
    let starts_sentence = |i: usize| {
        i == 0 || {
            let prev = &toks[i - 1];
            text[prev.end - prev.trail..toks[i].start].contains(['.', '?', '!', '\n'])
        }
    };

    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    let mut i = 0;
    while i < toks.len() {
        if parts[i].is_empty() || !number_word(parts[i][0]) || guarded[i] {
            i += 1;
            continue;
        }
        // The run: tokens of number words with no punctuation between them.
        let mut end = i + 1;
        while end < toks.len()
            && !parts[end].is_empty()
            && !guarded[end]
            && toks[end - 1].trail == 0
            && toks[end].lead == 0
        {
            end += 1;
        }
        // A run cannot end on a word that only joins ("and", "point", "per").
        while end > i + 1 && matches!(parts[end - 1].as_slice(), [w] if matches!(*w, "and" | "point" | "per")) {
            end -= 1;
        }
        let ws: Vec<&str> = parts[i..end].iter().flatten().copied().collect();
        // A capital inside the sentence marks a name: "Twenty One Pilots".
        let named = (i..end).any(|k| core(&toks[k]).starts_with(char::is_uppercase) && !starts_sentence(k));
        let prev = i.checked_sub(1).map(|p| lower[p].as_str());
        let percentage = toks[end - 1].trail == 0 && lower.get(end).is_some_and(|w| w == "percentage");
        // "Q four", "H one": a capital letter, then a number under 100.
        let code_letter = i
            .checked_sub(1)
            .filter(|&p| {
                let w = core(&toks[p]);
                w.len() == 1
                    && w.chars().all(|c| c.is_ascii_uppercase() && !matches!(c, 'A' | 'I' | 'O'))
                    && toks[p].trail == 0
                    && toks[i].lead == 0
                    && !guarded[p]
            });
        let code = code_letter.and_then(|_| match ws.as_slice() {
            ["zero"] => Some(0),
            _ => cardinal(&ws, 0).filter(|c| c.used == ws.len() && c.value < 100).map(|c| c.value),
        });
        let replacement = if named {
            None
        } else if let (Some(p), Some(v)) = (code_letter, code) {
            Some((p, format!("{}{v}", core(&toks[p]))))
        } else {
            written(&ws, prev, percentage).map(|s| (i, s))
        };
        if let Some((first, digits)) = replacement {
            let (a, b) = (&toks[first], &toks[end - 1]);
            out.push_str(&text[pos..a.start + a.lead]);
            out.push_str(&digits);
            pos = b.end - b.trail;
        }
        i = end;
    }
    out.push_str(&text[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(text: &str) -> String {
        convert(text, &[])
    }

    #[test]
    fn percents() {
        assert_eq!(n("Growth was eleven percent this quarter."), "Growth was 11% this quarter.");
        assert_eq!(n("Seventy five percent of users."), "75% of users.");
        assert_eq!(n("It's up five percent."), "It's up 5%.");
        assert_eq!(n("Up two point five percent, then down."), "Up 2.5%, then down.");
        assert_eq!(n("I'm one hundred percent sure."), "I'm 100% sure.");
        assert_eq!(n("About ten per cent."), "About 10%.");
        assert_eq!(n("Down by eight percentage points."), "Down by 8 percentage points.");
    }

    #[test]
    fn years() {
        assert_eq!(n("Back in twenty nineteen, we grew."), "Back in 2019, we grew.");
        assert_eq!(n("Below the twenty twenty peak."), "Below the 2020 peak.");
        assert_eq!(n("In twenty twenty one we shipped it."), "In 2021 we shipped it.");
        assert_eq!(n("Born in nineteen eighty four."), "Born in 1984.");
        assert_eq!(n("Since twenty oh five."), "Since 2005.");
        assert_eq!(n("Since twenty ten."), "Since 2010.");
    }

    #[test]
    fn codes() {
        assert_eq!(n("Revenue in Q four was strong."), "Revenue in Q4 was strong.");
        assert_eq!(n("Sales in H one and H two."), "Sales in H1 and H2.");
        assert_eq!(n("It's a P zero bug."), "It's a P0 bug.");
        assert_eq!(n("Press F twelve."), "Press F12.");
    }

    #[test]
    fn numbers_of_two_or_more_words() {
        assert_eq!(n("We hired seventy five people."), "We hired 75 people.");
        assert_eq!(n("It goes back one hundred and seventy years."), "It goes back 170 years.");
        assert_eq!(n("Nearly ninety four million euro."), "Nearly 94 million euro.");
        assert_eq!(n("It brought in eight hundred million dollars."), "It brought in 800 million dollars.");
        assert_eq!(n("We sold two thousand five hundred units."), "We sold 2500 units.");
        assert_eq!(n("About two thousand people."), "About 2000 people.");
        assert_eq!(n("We have twenty-one days."), "We have 21 days.");
        assert_eq!(n("In two thousand and five."), "In 2005.");
        assert_eq!(n("Two million three hundred thousand rows."), "2,300,000 rows.");
        assert_eq!(n("Fifty thousand euro."), "50,000 euro.");
        assert_eq!(n("It's about forty five."), "It's about 45.");
    }

    #[test]
    fn decimals() {
        assert_eq!(n("Version three point one four is out."), "Version 3.14 is out.");
        assert_eq!(n("Use node twenty two point oh."), "Use node 22.0.");
        assert_eq!(n("We raised one point five billion."), "We raised 1.5 billion.");
    }

    #[test]
    fn leaves_words_that_are_not_clearly_a_number() {
        for said in [
            "One of the best.",
            "I had two coffees.",
            "The red one, not the blue one.",
            "It's ten times better.",
            "Let's play twenty questions.",
            "Count one two three.",
            "Five six seven eight.",
            "Meet at three thirty.",
            "It costs one fifty.",
            "At one point five of us left.",
            "About a hundred people.",
            "Twelve hundred is the limit.",
            "The twenty first of March.",
            "We said five and six.",
            "Above two hundred zero zero.",
            "A four page memo.",
            "I two think so.",
            "A twenty-one-year-old came.",
            "Twenty, nineteen, eighteen.",
            "We're the main point two of us agree.",
            "Oh, nine of them.",
            "Nineteen of them.",
            "Minus eighteen, then minus fifteen.",
        ] {
            assert_eq!(n(said), said);
        }
    }

    #[test]
    fn leaves_names_with_numbers_in_them() {
        assert_eq!(n("We saw Twenty One Pilots live."), "We saw Twenty One Pilots live.");
        assert_eq!(n("Twenty One Pilots played."), "Twenty One Pilots played.");
        assert_eq!(n("Grab it at Seven Eleven."), "Grab it at Seven Eleven.");
    }

    #[test]
    fn leaves_a_vocabulary_phrase_alone() {
        let protected = ["twenty one pilots".to_string()];
        assert_eq!(convert("i like twenty one pilots and twenty one songs", &protected), "i like twenty one pilots and 21 songs");
    }

    #[test]
    fn keeps_line_breaks_and_punctuation() {
        assert_eq!(n("Total: \"seventy five\" items.\nDone."), "Total: \"75\" items.\nDone.");
        assert_eq!(n(""), "");
    }
}
