//! Spoken numbers to digits, only where the reading is unambiguous: percents
//! ("eleven percent" → "11%"), years ("twenty nineteen" → "2019"), codes
//! ("Q four" → "Q4"), decimals ("two point five" → "2.5") and numbers of two
//! or more words from 10 up ("seventy five" → "75", "ninety four million" →
//! "94 million") and times after "at", "it's" or before "pm" ("at three
//! thirty" → "at 3:30"). Everything else stays as words: "one of them", "ten
//! times better", "it costs one fifty", "one two three". A wrong number is worse than a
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

/// "five twenty six" → "5:26", "nine oh five" → "9:05": an hour from one to
/// twelve, then minutes.
fn time(ws: &[&str]) -> Option<String> {
    let hour = match *ws.first()? {
        "ten" => 10,
        "eleven" => 11,
        "twelve" => 12,
        w => unit(w).filter(|u| *u > 0)?,
    };
    let minutes = match ws[1..] {
        ["oh", u] => unit(u).filter(|u| *u > 0)?,
        _ => match below100(ws, 1) {
            Some((v, n)) if (10..60).contains(&v) && 1 + n == ws.len() => v,
            _ => return None,
        },
    };
    Some(format!("{hour}:{minutes:02}"))
}

/// Words before a time that make it one: "at five thirty", "it's nine
/// fifteen". Not "is" or "about", which as often come before a price.
const TIME_BEFORE: [&str; 6] = ["at", "it's", "by", "until", "till", "around"];
/// Words after a time that make it one, with their dots dropped.
const TIME_AFTER: [&str; 4] = ["am", "pm", "a.m", "p.m"];
/// Words after a number that make it a price or an amount, never a time.
const AMOUNTS: [&str; 8] = ["dollars", "dollar", "euro", "euros", "pounds", "cents", "percent", "bucks"];

const ORDINALS: [&str; 19] = [
    "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh",
    "twelfth", "thirteenth", "fourteenth", "fifteenth", "sixteenth", "seventeenth", "eighteenth", "nineteenth",
];
const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];

/// A day of the month in words: "sixth", "twentieth", "twenty sixth".
fn ordinal(ws: &[&str]) -> Option<u64> {
    let day = |w: &str| ORDINALS.iter().position(|o| *o == w).map(|i| i as u64 + 1);
    match *ws {
        ["twentieth"] => Some(20),
        ["thirtieth"] => Some(30),
        [w] => day(w),
        ["twenty", w] => day(w).filter(|d| *d < 10).map(|d| 20 + d),
        ["thirty", "first"] => Some(31),
        _ => None,
    }
}

/// 26 as "26th", 1 as "1st".
fn with_suffix(d: u64) -> String {
    let suffix = match (d % 10, d % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{d}{suffix}")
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
    let month = |k: usize| toks.get(k).is_some_and(|t| MONTHS.contains(&core(t)));
    // A day in words, from one token ("sixth", "twenty-sixth") or two
    // ("twenty sixth"), with no punctuation inside: its value and end.
    let day_at = |k: usize| -> Option<(u64, usize)> {
        let one: Vec<&str> = lower.get(k)?.split('-').collect();
        if toks[k].lead > 0 || guarded[k] {
            return None;
        }
        if let Some(d) = ordinal(&one) {
            return Some((d, k + 1));
        }
        let two = [lower[k].as_str(), lower.get(k + 1)?.as_str()];
        (toks[k].trail == 0 && toks[k + 1].lead == 0 && !guarded[k + 1]).then_some(())?;
        ordinal(&two).map(|d| (d, k + 2))
    };
    while i < toks.len() {
        // "January twenty sixth" → "January 26th", "the twenty first of
        // March" → "the 21st of March". Elsewhere an ordinal stays a word.
        let day = day_at(i).filter(|&(_, e)| {
            // "May second thoughts" opens with the verb, not the month.
            i > 0 && month(i - 1) && toks[i - 1].trail == 0 && !(core(&toks[i - 1]) == "May" && starts_sentence(i - 1))
                || toks[e - 1].trail == 0 && lower.get(e).is_some_and(|w| w == "of") && toks[e].trail == 0 && month(e + 1)
        });
        if let Some((d, e)) = day {
            let (a, b) = (&toks[i], &toks[e - 1]);
            out.push_str(&text[pos..a.start + a.lead]);
            out.push_str(&with_suffix(d));
            pos = b.end - b.trail;
            i = e;
            continue;
        }
        if parts[i].is_empty() || !number_word(parts[i][0]) || guarded[i] {
            i += 1;
            continue;
        }
        // The run: tokens of number words with no punctuation between them.
        let run_end = |i: usize| {
            let mut end = i + 1;
            while end < toks.len()
                && !parts[end].is_empty()
                && !guarded[end]
                && toks[end - 1].trail == 0
                && toks[end].lead == 0
            {
                end += 1;
            }
            end
        };
        let mut end = run_end(i);
        // A run cannot end on a word that only joins ("and", "point", "per").
        while end > i + 1 && matches!(parts[end - 1].as_slice(), [w] if matches!(*w, "and" | "point" | "per")) {
            end -= 1;
        }
        let ws: Vec<&str> = parts[i..end].iter().flatten().copied().collect();
        // A capital inside the sentence marks a name: "Twenty One Pilots".
        let named_at = |a: usize, b: usize| (a..b).any(|k| core(&toks[k]).starts_with(char::is_uppercase) && !starts_sentence(k));
        let named = named_at(i, end);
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
        // A time: "at five twenty six", "it's twelve, forty-five." (the
        // recognizer sometimes puts a comma after the hour), "nine fifteen pm".
        let after = |end: usize| lower.get(end).map(|w| w.trim_end_matches('.')).filter(|_| toks[end - 1].trail == 0);
        // "it is" counts as "it's".
        let it_is = prev == Some("is") && i >= 2 && lower[i - 2] == "it" && toks[i - 2].trail == 0;
        let cued_before = (it_is || prev.is_some_and(|p| TIME_BEFORE.contains(&p))) && toks[i].lead == 0;
        let cued_after = |end: usize| after(end).is_some_and(|w| TIME_AFTER.contains(&w));
        let mut clock = None;
        if !named && (cued_before || cued_after(end)) {
            if !after(end).is_some_and(|w| AMOUNTS.contains(&w)) {
                clock = time(&ws).map(|t| (end, t));
            }
        }
        // The hour alone, a comma, then minutes: after a cue when they end the
        // sentence, or before "pm" with no cue: "twelve, forty-five pm".
        if !named && clock.is_none() && ws.len() == 1 && end < toks.len() && !parts[end].is_empty() {
            let comma = &text[toks[end - 1].end - toks[end - 1].trail..toks[end - 1].end];
            let end2 = run_end(end);
            if comma == "," {
                let last = &toks[end2 - 1];
                let ends = last.trail > 0 && !text[last.end - last.trail..last.end].starts_with(',') || end2 == toks.len();
                let closes = cued_before && ends || cued_after(end2);
                let mut both = ws.clone();
                both.extend(parts[end..end2].iter().flatten().copied());
                if closes && !named_at(end, end2) {
                    clock = time(&both).map(|t| (end2, t));
                }
            }
        }
        let replacement = if let Some((e, t)) = clock {
            end = e;
            Some((i, t))
        } else if named {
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
    fn times() {
        assert_eq!(n("Meet at three thirty."), "Meet at 3:30.");
        assert_eq!(n("It's twelve, forty-five."), "It's 12:45.");
        assert_eq!(n("What time is it? It's five twenty six."), "What time is it? It's 5:26.");
        assert_eq!(n("The call is at nine oh five tomorrow."), "The call is at 9:05 tomorrow.");
        assert_eq!(n("Back by ten fifteen."), "Back by 10:15.");
        assert_eq!(n("Lunch is eleven forty five am."), "Lunch is 11:45 am.");
        assert_eq!(n("We land six twenty p.m. local."), "We land 6:20 p.m. local.");
        assert_eq!(n("It's twelve, forty-five pm."), "It's 12:45 pm.");
        assert_eq!(n("It is twelve, forty-five PM."), "It is 12:45 PM.");
        assert_eq!(n("Twelve, forty-five PM works."), "12:45 PM works.");
        assert_eq!(n("It is five twenty six."), "It is 5:26.");
    }

    #[test]
    fn leaves_what_only_looks_like_a_time() {
        for said in [
            "It costs one fifty.",
            "The price is five twenty.",
            "I have five twenty dollar bills.",
            "Sell at five twenty dollars.",
            "It's one fifty percent.",
            "At twelve, forty-five people came.",
            "At twelve, forty-five, and sixty.",
            "Be there at thirteen twenty.",
            "It's three sixty.",
            "At three, then four.",
            "It is one fifty dollars.",
            "Twelve, forty-five people.",
            "This is five twenty.",
        ] {
            assert!(!n(said).contains(':'), "{said} → {}", n(said));
        }
    }

    #[test]
    fn days_of_the_month() {
        assert_eq!(n("January twenty sixth, twenty twenty six."), "January 26th, 2026.");
        assert_eq!(n("Due March first."), "Due March 1st.");
        assert_eq!(n("On June twenty-second we ship."), "On June 22nd we ship.");
        assert_eq!(n("The twenty first of March."), "The 21st of March.");
        assert_eq!(n("By the third of May."), "By the 3rd of May.");
        assert_eq!(n("July thirty first and August twelfth."), "July 31st and August 12th.");
        assert_eq!(n("January twenty six, twenty twenty six."), "January 26, 2026.");
    }

    #[test]
    fn leaves_ordinals_that_are_not_dates() {
        for said in [
            "First of all, thanks.",
            "Wait a second.",
            "The third option.",
            "It came in twenty first.",
            "The second of them.",
            "We march twenty first.",
            "January, first we plan.",
            "May second thoughts come.",
        ] {
            assert_eq!(n(said), said);
        }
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
            "Meet three thirty.",
            "It costs one fifty.",
            "At one point five of us left.",
            "About a hundred people.",
            "Twelve hundred is the limit.",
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

    #[test]
    fn keeps_list_markers_and_paragraphs() {
        assert_eq!(
            n("Order:\n1. twenty five chairs\n2. three tables\n\n- forty two cups\n- one hundred plates"),
            "Order:\n1. 25 chairs\n2. three tables\n\n- 42 cups\n- 100 plates"
        );
    }
}
