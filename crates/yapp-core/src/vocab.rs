//! Custom vocabulary: find-and-replace on a transcript, for words the model
//! keeps getting wrong.

/// Replace `heard` with `written` wherever it appears in a transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Word or phrase as the model writes it. Matched whole word, ignoring
    /// case. Empty when the rule only steers recognition toward `written`.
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

/// The written forms of `rules`, for steering the decoder toward them
/// ([`crate::bias`]). A rule needs no `heard` for this: a word on its own
/// steers and replaces nothing. Each form is given once.
pub fn phrases(rules: &[Rule]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for r in rules {
        let written = r.written.split_whitespace().collect::<Vec<_>>().join(" ");
        if !written.is_empty() && !out.contains(&written) {
            out.push(written);
        }
    }
    out
}

/// Like `apply`; with `capitalise` false (the plain style) an all-lowercase
/// replacement is never given a sentence-start capital.
pub fn apply_with(text: &str, rules: &[Rule], capitalise: bool) -> String {
    let tokens = tokenize(text);
    let rules: Vec<(Vec<String>, &str)> = rules
        .iter()
        .map(|r| {
            (key(&r.heard), r.written.trim())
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

/// The longest span, in words, that `propose` turns into a rule, on each side.
const MAX_SPAN: usize = 4;

/// Rules that would turn `original` into the user's `corrected` text: one per
/// span of up to `MAX_SPAN` words replaced by up to `MAX_SPAN` others, in text
/// order. Words are compared without the punctuation around them but with their
/// capitals, so a capitals-only fix counts. Insertions and deletions give
/// nothing. Nothing is proposed for a `heard` that is already a rule's `heard`
/// or `written` (ignoring case): that rule is the one to edit. Nor for a span
/// with punctuation or a lone dash between its words, which `apply` would never
/// match.
pub fn propose(original: &str, corrected: &str, existing: &[Rule]) -> Vec<Rule> {
    let tokens = tokenize(original);
    let lower: Vec<String> = tokens.iter().map(|t| core(&original[t.clone()]).to_lowercase()).collect();
    // Only tokens that hold a word are compared; a lone dash is punctuation.
    // `at` is each compared word's place among all the tokens.
    let at: Vec<usize> = (0..tokens.len()).filter(|&t| !lower[t].is_empty()).collect();
    let old: Vec<&str> = at.iter().map(|&t| &original[tokens[t].clone()]).collect();
    let new: Vec<&str> =
        tokenize(corrected).into_iter().map(|t| &corrected[t]).filter(|t| !core(t).is_empty()).collect();

    // common[i][j]: length of the longest common word sequence of old[i..] and new[j..].
    let mut common = vec![vec![0u32; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            common[i][j] = if core(old[i]) == core(new[j]) {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }

    // A word-only row (empty heard form) replaces nothing, so it must not block a proposal.
    let mut seen: Vec<Vec<String>> = Vec::new();
    for r in existing {
        let heard = key(&r.heard);
        if !heard.is_empty() {
            seen.push(heard);
            seen.push(key(&r.written));
        }
    }
    let mut proposed = Vec::new();
    // Walk both texts; the words between two kept ones are a changed span.
    let (mut i, mut j, mut from_i, mut from_j) = (0, 0, 0, 0);
    loop {
        let kept = i < old.len() && j < new.len() && core(old[i]) == core(new[j]);
        let end = i == old.len() && j == new.len();
        if kept || end {
            let span = 1..=MAX_SPAN;
            if span.contains(&(i - from_i)) && span.contains(&(j - from_j)) {
                let heard = core(&old[from_i..i].join(" ")).to_string();
                let written = core(&new[from_j..j].join(" ")).to_string();
                let heard_key = key(&heard);
                if matches(original, &tokens, &lower, at[from_i], &heard_key) && !seen.contains(&heard_key) {
                    seen.push(heard_key);
                    proposed.push(Rule { heard, written });
                }
            }
            if end {
                return proposed;
            }
            i += 1;
            j += 1;
            (from_i, from_j) = (i, j);
        } else if j == new.len() || (i < old.len() && common[i + 1][j] >= common[i][j + 1]) {
            i += 1;
        } else {
            j += 1;
        }
    }
}

/// A phrase as rules compare it: its words without punctuation, in lowercase.
fn key(phrase: &str) -> Vec<String> {
    phrase.split_whitespace().map(|w| core(w).to_lowercase()).filter(|w| !w.is_empty()).collect()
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

/// Whether token `i` begins a sentence: it is first, follows a line break,
/// a `- ` list marker or a token ending in `.`, `?` or `!` (a `1.` marker too).
fn starts_sentence(text: &str, tokens: &[std::ops::Range<usize>], i: usize) -> bool {
    let Some(prev) = i.checked_sub(1).map(|p| &tokens[p]) else {
        return true;
    };
    text[prev.end..tokens[i].start].contains('\n')
        || &text[prev.clone()] == "-" && starts_sentence(text, tokens, i - 1)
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
    fn a_word_on_its_own_steers_but_replaces_nothing() {
        let r = rules(&[("", "Kubernetes"), ("jason", "")]);
        assert_eq!(phrases(&r), ["Kubernetes"]);
        assert_eq!(apply("jason runs kubernetes", &r), "jason runs kubernetes");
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
    fn a_list_item_starts_a_sentence() {
        let r = rules(&[("cooper netties", "kubernetes")]);
        assert_eq!(
            apply("Down:\n- cooper netties\n1. cooper netties\nnot - cooper netties", &r),
            "Down:\n- Kubernetes\n1. Kubernetes\nnot - kubernetes"
        );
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

    #[test]
    fn proposes_a_one_word_fix_without_the_punctuation_next_to_it() {
        assert_eq!(propose("Ask (jon), please.", "Ask (John), please.", &[]), rules(&[("jon", "John")]));
    }

    #[test]
    fn proposes_a_phrase_fix() {
        assert_eq!(propose("I use open ai daily", "I use OpenAI daily", &[]), rules(&[("open ai", "OpenAI")]));
    }

    #[test]
    fn proposes_a_capitals_only_fix() {
        assert_eq!(propose("push to github now", "push to GitHub now", &[]), rules(&[("github", "GitHub")]));
    }

    #[test]
    fn proposes_a_fix_for_a_word_only_row_but_not_for_a_replacement_row() {
        let word_only = rules(&[("", "Kubernetes")]);
        assert_eq!(propose("run kubernetes now", "run Kubernetes now", &word_only), rules(&[("kubernetes", "Kubernetes")]));
        let replacing = rules(&[("git hub", "Github")]);
        assert_eq!(propose("push to github now", "push to GitHub now", &replacing), []);
    }

    #[test]
    fn proposes_nothing_for_a_punctuation_change() {
        assert_eq!(propose("well it works - mostly", "Well, it works mostly!", &[]), rules(&[("well", "Well")]));
        assert_eq!(propose("well it works - mostly", "well, it works mostly!", &[]), []);
    }

    #[test]
    fn proposes_nothing_for_an_insertion_or_deletion() {
        assert_eq!(propose("send the file", "send me the file", &[]), []);
        assert_eq!(propose("send me the file", "send the file", &[]), []);
    }

    #[test]
    fn proposes_only_spans_of_up_to_four_words() {
        assert_eq!(propose("x a b c d y", "x e f g h y", &[]), rules(&[("a b c d", "e f g h")]));
        assert_eq!(propose("x a b c d e y", "x f y", &[]), []);
        assert_eq!(propose("x a y", "x b c d e f y", &[]), []);
    }

    #[test]
    fn proposes_no_rule_that_could_not_match_the_original() {
        assert_eq!(propose("ask jon, smyth today", "ask John Smith today", &[]), []);
        assert_eq!(propose("use get - hub now", "use GitHub now", &[]), []);
    }

    #[test]
    fn skips_what_an_existing_rule_covers() {
        let existing = rules(&[("Sequel", "SQL"), ("git hub", "Github")]);
        assert_eq!(propose("a sequel b", "a Postgres b", &existing), []);
        assert_eq!(propose("on github today", "on GitHub today", &existing), []);
    }

    #[test]
    fn proposes_each_fix_once_in_text_order() {
        assert_eq!(
            propose("jon uses get hub and Jon likes it", "John uses GitHub and John likes it", &[]),
            rules(&[("jon", "John"), ("get hub", "GitHub")])
        );
    }

    #[test]
    fn proposes_nothing_for_equal_or_empty_texts() {
        assert_eq!(propose("same text", "same text", &[]), []);
        assert_eq!(propose("some text", "", &[]), []);
    }
}
