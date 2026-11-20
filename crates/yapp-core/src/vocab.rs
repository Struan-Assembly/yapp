//! Custom vocabulary: find-and-replace on a transcript, for words the model
//! keeps getting wrong.

/// Replace `heard` with `written` wherever it appears in a transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Word or phrase as the model writes it. Matched whole word, ignoring case.
    pub heard: String,
    /// Exactly what to write instead.
    pub written: String,
}

/// Applies the rules to `text`. Matches whole words or phrases, ignoring case
/// and the punctuation next to a word, which is kept ("open ai," becomes
/// "OpenAI,"). Longer rules win over shorter overlapping ones, and each match
/// is replaced once: replacements are never matched again. An all-lowercase
/// replacement that starts a sentence gets a capital first letter; one with
/// any capital ("iPhone") is always written as typed. Rules with an empty
/// `heard` or `written` are skipped, so a half-filled rule removes nothing.
pub fn apply(text: &str, rules: &[Rule]) -> String {
    apply_with(text, rules, true)
}

/// Like `apply`; with `capitalise` false (the plain style) an all-lowercase
/// replacement is never given a sentence-start capital.
pub fn apply_with(text: &str, rules: &[Rule], capitalise: bool) -> String {
    let tokens = tokenize(text);
    let rules: Vec<(Vec<String>, &str)> = rules
        .iter()
        .map(|r| {
            let words = r.heard.split_whitespace().map(|w| core(w).to_lowercase()).filter(|w| !w.is_empty());
            (words.collect::<Vec<_>>(), r.written.trim())
        })
        .filter(|(words, written)| !words.is_empty() && !written.is_empty())
        .collect();
    if rules.is_empty() || tokens.is_empty() {
        return text.to_string();
    }
    let lower: Vec<String> = tokens.iter().map(|t| core(&text[t.clone()]).to_lowercase()).collect();

    // Every place each rule matches, as (first token, word count, rule).
    let mut found = Vec::new();
    for (r, (words, _)) in rules.iter().enumerate() {
        for start in 0..tokens.len() {
            if matches(text, &tokens, &lower, start, words) {
                found.push((start, words.len(), r));
            }
        }
    }
    // Longest first, then leftmost, then the earlier rule; keep those that
    // do not overlap one already kept.
    found.sort_by_key(|&(start, len, r)| (std::cmp::Reverse(len), start, r));
    let mut taken = vec![false; tokens.len()];
    let mut kept = Vec::new();
    for (start, len, r) in found {
        if taken[start..start + len].iter().all(|t| !t) {
            taken[start..start + len].iter_mut().for_each(|t| *t = true);
            kept.push((start, len, r));
        }
    }
    kept.sort_unstable();

    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    for (start, len, r) in kept {
        let first = &tokens[start];
        let last = &tokens[start + len - 1];
        let (lead, _) = split_punct(&text[first.clone()]);
        let (_, trail) = split_punct(&text[last.clone()]);
        let written = rules[r].1;
        out.push_str(&text[pos..first.start]);
        out.push_str(lead);
        if capitalise && starts_sentence(text, &tokens, start) && !written.chars().any(char::is_uppercase) {
            let mut chars = written.chars();
            out.extend(chars.next().into_iter().flat_map(char::to_uppercase));
            out.push_str(chars.as_str());
        } else {
            out.push_str(written);
        }
        out.push_str(trail);
        pos = last.end;
    }
    out.push_str(&text[pos..]);
    out
}

/// Whether the rule's words match the tokens from `start`. Punctuation may sit
/// before the first word and after the last, not between them.
fn matches(text: &str, tokens: &[std::ops::Range<usize>], lower: &[String], start: usize, words: &[String]) -> bool {
    let end = start + words.len();
    if end > tokens.len() {
        return false;
    }
    (start..end).zip(words).all(|(i, w)| {
        let (lead, trail) = split_punct(&text[tokens[i].clone()]);
        lower[i] == *w && (i == start || lead.is_empty()) && (i == end - 1 || trail.is_empty())
    })
}

/// Whether token `i` begins a sentence: it is first, follows a line break, or
/// follows a token ending in `.`, `?` or `!`.
fn starts_sentence(text: &str, tokens: &[std::ops::Range<usize>], i: usize) -> bool {
    let Some(prev) = i.checked_sub(1).map(|p| &tokens[p]) else {
        return true;
    };
    text[prev.end..tokens[i].start].contains('\n')
        || text[prev.clone()].trim_end_matches(['"', '\'', ')', ']', '”', '’']).ends_with(['.', '?', '!'])
}

/// Byte ranges of the whitespace-separated tokens.
fn tokenize(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                tokens.push(s..i);
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push(s..text.len());
    }
    tokens
}

/// A token without the punctuation around it.
fn core(token: &str) -> &str {
    token.trim_matches(|c: char| !c.is_alphanumeric())
}

/// The punctuation before and after a token's word.
fn split_punct(token: &str) -> (&str, &str) {
    let word = core(token);
    if word.is_empty() {
        return (token, "");
    }
    let start = word.as_ptr() as usize - token.as_ptr() as usize;
    (&token[..start], &token[start + word.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(pairs: &[(&str, &str)]) -> Vec<Rule> {
        pairs.iter().map(|(h, w)| Rule { heard: h.to_string(), written: w.to_string() }).collect()
    }

    #[test]
    fn whole_words_only() {
        assert_eq!(apply("The cat sat on a catalog.", &rules(&[("cat", "dog")])), "The dog sat on a catalog.");
    }

    #[test]
    fn ignores_case() {
        assert_eq!(apply("Sequel is fast", &rules(&[("sequel", "SQL")])), "SQL is fast");
    }

    #[test]
    fn matches_a_phrase() {
        assert_eq!(apply("I use open ai daily", &rules(&[("Open AI", "OpenAI")])), "I use OpenAI daily");
    }

    #[test]
    fn keeps_punctuation_next_to_the_match() {
        let r = rules(&[("open ai", "OpenAI")]);
        assert_eq!(apply("Ask open ai, then (open ai).", &r), "Ask OpenAI, then (OpenAI).");
        // A comma inside the phrase is a break, not a match.
        assert_eq!(apply("Open, AI said", &r), "Open, AI said");
    }

    #[test]
    fn writes_the_replacement_as_typed() {
        assert_eq!(apply("deploy to cooper netties", &rules(&[("cooper netties", "Kubernetes")])), "deploy to Kubernetes");
        assert_eq!(apply("my k eight s", &rules(&[("k eight s", "k8S")])), "my k8S");
    }

    #[test]
    fn capitalises_a_lowercase_replacement_at_a_sentence_start() {
        let r = rules(&[("cooper netties", "kubernetes"), ("eye phone", "iPhone")]);
        assert_eq!(
            apply("Cooper netties is down. Restart cooper netties? Cooper netties.\ncooper netties", &r),
            "Kubernetes is down. Restart kubernetes? Kubernetes.\nKubernetes"
        );
        assert_eq!(apply("Eye phone works. \"Eye phone\" too", &r), "iPhone works. \"iPhone\" too");
    }

    #[test]
    fn plain_style_keeps_a_lowercase_replacement_lowercase() {
        let r = rules(&[("cube cuddle", "kubectl"), ("eye phone", "iPhone")]);
        assert_eq!(apply_with("cube cuddle get pods\ncube cuddle apply", &r, false), "kubectl get pods\nkubectl apply");
        assert_eq!(apply_with("eye phone works", &r, false), "iPhone works");
        assert_eq!(apply_with("cube cuddle get pods", &r, true), "Kubectl get pods");
    }

    #[test]
    fn longer_rules_win_and_apply_once() {
        let r = rules(&[("york", "Yorkshire"), ("new york", "New York City"), ("city", "City of London")]);
        assert_eq!(apply("new york is big", &r), "New York City is big");
        // A shorter rule that starts first still loses to a longer overlapping one.
        let r = rules(&[("new york", "NY"), ("york city hall", "YCH")]);
        assert_eq!(apply("new york city hall", &r), "new YCH");
    }

    #[test]
    fn no_usable_rules_leave_text_unchanged() {
        let text = "Nothing  to change here.";
        assert_eq!(apply(text, &[]), text);
        assert_eq!(apply(text, &rules(&[("", "x"), ("here", "")])), text);
    }
}
