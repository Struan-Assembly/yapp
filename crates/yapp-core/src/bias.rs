//! Steers the greedy TDT decode toward the user's Vocabulary words, so a name
//! the model does not know is written right the first time.
//!
//! Each phrase is cut into the model's own word pieces (the ones
//! `engine::detokenize` joins), every way the vocabulary allows, and those
//! token ids go into a prefix tree. While decoding, a token that starts a
//! phrase or continues the one being matched gets [`BONUS`] added to its
//! logit, only where it changes which word the model writes, never where the
//! model hears no word or has finished one (see `Bias::pick`). Blank and the
//! duration logits are never boosted.
//!
//! A partial match that is abandoned gives its bonus back: the decode returns
//! to the step where the bonus first changed the model's choice in that match
//! and takes the model's own choice there, the way hotword boosting in
//! sherpa-onnx drops the score a failed match had earned. So the boost cannot
//! leave half a name behind. A whole phrase is taken back the same way when
//! it is glued to the rest of a word, or overruled the model by more than
//! [`Bonus::cost`] allows. With no phrases the decode is the plain greedy
//! one, token for token.
//!
//! No ONNX here: [`decode`] takes the joint as a function, so the scoring is
//! tested on made-up logits.

use std::collections::HashMap;

use anyhow::{bail, Result};

/// What is added to the logit of a token that starts a phrase, and of one
/// that continues the phrase being matched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bonus {
    pub start: f32,
    pub next: f32,
    /// Most the model's own choices may lose per char of the phrase, summed
    /// over a whole match (raw best logit minus the chosen one, at each step
    /// the bonus decided). A match that overrules the model by more is taken
    /// back when it ends, so a name only replaces what sounded close to it.
    pub cost: f32,
}

/// Chosen by measurement with the transcribe example on spoken names, on
/// natural speech and on clips cut mid-sentence with trailing silence, with
/// words that were not said. A continuation of 10 fixed names that 8 left
/// wrong; 12 put listed words in place of said ones. The start bonus made no
/// difference between 2 and 6, so it is kept low. The cost cap of 2 per char
/// sits between the names that were fixed (Thandiwe cost the model 1.5 per
/// char) and the said words a name took over ("toll bridge" to "Tauri", 2.7).
pub const BONUS: Bonus = Bonus { start: 4.0, next: 10.0, cost: 2.0 };

/// Most tokens the decoder may emit without advancing a frame.
pub const MAX_SYMBOLS_PER_FRAME: usize = 10;

const ROOT: usize = 0;

/// The model's word pieces by text, for cutting phrases into tokens.
pub struct Pieces {
    ids: HashMap<String, usize>,
    /// Longest piece, in chars.
    longest: usize,
    /// By token id: the piece begins a word ("▁").
    word_start: Vec<bool>,
    /// By token id: the piece goes on with the word before it (a letter or
    /// digit with no "▁"), unlike punctuation.
    inner: Vec<bool>,
}

impl Pieces {
    /// Indexes a token table; control tokens such as `<blk>` are left out, so
    /// a phrase can never contain them.
    pub fn new(vocab: &[String]) -> Self {
        let mut ids = HashMap::new();
        let mut longest = 0;
        for (id, piece) in vocab.iter().enumerate() {
            if piece.is_empty() || (piece.starts_with('<') && piece.ends_with('>')) {
                continue;
            }
            longest = longest.max(piece.chars().count());
            ids.entry(piece.clone()).or_insert(id);
        }
        let word_start = vocab.iter().map(|p| p.starts_with('\u{2581}')).collect();
        let inner = vocab
            .iter()
            .map(|p| !(p.starts_with('<') && p.ends_with('>')) && p.chars().next().is_some_and(char::is_alphanumeric))
            .collect();
        Self { ids, longest, word_start, inner }
    }

    /// `phrase` as the model writes it: each word starts with "▁".
    fn text(phrase: &str) -> Vec<char> {
        phrase.split_whitespace().flat_map(|w| std::iter::once('\u{2581}').chain(w.chars())).collect()
    }

    /// Every piece that covers `chars[from..to]` exactly, as (token, to).
    fn steps(&self, chars: &[char], from: usize) -> Vec<(usize, usize)> {
        (from + 1..=(from + self.longest).min(chars.len()))
            .filter_map(|to| self.ids.get(&chars[from..to].iter().collect::<String>()).map(|&id| (id, to)))
            .collect()
    }
}

#[derive(Default)]
struct Node {
    children: Vec<(usize, usize)>,
    /// A whole phrase ends here.
    end: bool,
    /// Chars of phrase text up to here, with the "▁" before each word.
    len: usize,
}

/// The prefix tree of the phrases' tokens.
pub struct Bias {
    nodes: Vec<Node>,
    bonus: Bonus,
    word_start: Vec<bool>,
    inner: Vec<bool>,
}

impl Bias {
    /// No phrases: the decode is the model's own.
    pub fn none() -> Self {
        Self { nodes: vec![Node::default()], bonus: Bonus { start: 0.0, next: 0.0, cost: 0.0 }, word_start: Vec::new(), inner: Vec::new() }
    }

    /// Builds the tree. A node is a start of some phrase's text, so every
    /// way of cutting a phrase into pieces leads to its end, and phrases that
    /// begin alike share nodes. Phrases that cannot be written in the model's
    /// pieces are left out.
    pub fn new<S: AsRef<str>>(phrases: &[S], pieces: &Pieces, bonus: Bonus) -> Self {
        let mut bias = Self::none();
        bias.bonus = bonus;
        bias.word_start = pieces.word_start.clone();
        bias.inner = pieces.inner.clone();
        let mut node_of: HashMap<String, usize> = HashMap::from([(String::new(), ROOT)]);
        for phrase in phrases {
            let chars = Pieces::text(phrase.as_ref());
            if chars.is_empty() {
                continue;
            }
            let steps: Vec<Vec<(usize, usize)>> = (0..chars.len()).map(|i| pieces.steps(&chars, i)).collect();
            // Offsets from which the rest of the phrase can be written.
            let mut alive = vec![false; chars.len() + 1];
            alive[chars.len()] = true;
            for i in (0..chars.len()).rev() {
                alive[i] = steps[i].iter().any(|&(_, to)| alive[to]);
            }
            if !alive[0] {
                continue;
            }
            let mut node_at = |bias: &mut Self, i: usize| -> usize {
                let key: String = chars[..i].iter().collect();
                *node_of.entry(key).or_insert_with(|| {
                    bias.nodes.push(Node { len: i, ..Node::default() });
                    bias.nodes.len() - 1
                })
            };
            for i in (0..chars.len()).filter(|&i| alive[i]) {
                let from = node_at(&mut bias, i);
                for &(token, to) in steps[i].iter().filter(|&&(_, to)| alive[to]) {
                    let next = node_at(&mut bias, to);
                    if bias.child(from, token).is_none() {
                        bias.nodes[from].children.push((token, next));
                    }
                }
            }
            let end = node_at(&mut bias, chars.len());
            bias.nodes[end].end = true;
        }
        bias
    }

    pub fn is_empty(&self) -> bool {
        self.nodes[ROOT].children.is_empty()
    }

    fn child(&self, node: usize, token: usize) -> Option<usize> {
        self.nodes[node].children.iter().find(|(t, _)| *t == token).map(|&(_, c)| c)
    }

    /// Whether a match ending at `node` overruled the model by more than
    /// [`Bonus::cost`] allows.
    fn too_costly(&self, node: usize, cost: f32) -> bool {
        cost > self.bonus.cost * self.nodes[node].len as f32
    }

    /// Outside a match, or just after a whole phrase, a new phrase may start.
    fn may_start(&self, node: usize) -> bool {
        node == ROOT || self.nodes[node].end
    }

    /// The token to emit at `node`: the best of the logits with the bonus on
    /// the tokens that may start or continue a phrase here. Ties keep the
    /// model's own choice `raw`. `rewriting` is true once the bonus has
    /// changed a choice in the current match.
    ///
    /// The bonus may only change which word the model writes, never add one
    /// where the model hears none:
    /// - a start, or a continuation that begins a new word ("United" after
    ///   "Americans"), needs the model itself to begin a word here;
    /// - a continuation never overrules punctuation, which says the model
    ///   has finished its word ("own." never becomes "owner");
    /// - a continuation overrules blank only to finish a word the bonus has
    ///   already rewritten, never to extend a word the model wrote itself.
    ///
    /// Otherwise a boost beating blank or a full stop after the last word
    /// made up names, or the rest of a name, in trailing silence.
    fn pick(&self, node: usize, logits: &[f32], raw: usize, blank: usize, rewriting: bool) -> usize {
        let kind = |t: usize| (self.word_start.get(t).copied().unwrap_or(false), self.inner.get(t).copied().unwrap_or(false));
        let (raw_start, raw_inner) = kind(raw);
        let (mut best, mut score) = (raw, logits[raw]);
        let mut consider = |t: usize, bonus: f32| {
            if let Some(&l) = logits.get(t) {
                if l + bonus > score {
                    (best, score) = (t, l + bonus);
                }
            }
        };
        if node != ROOT {
            for &(t, _) in &self.nodes[node].children {
                let allowed = if kind(t).0 {
                    raw_start
                } else {
                    raw_start || raw_inner || (raw == blank && rewriting)
                };
                if allowed {
                    consider(t, self.bonus.next);
                }
            }
        }
        if raw_start && self.may_start(node) {
            for &(t, _) in &self.nodes[ROOT].children {
                consider(t, self.bonus.start);
            }
        }
        best
    }

    /// Where the match goes after `token`, and whether that abandons a
    /// partial match. A whole phrase followed by more of the same word
    /// ("Tauri" then "ge") is abandoned too: the name would be glued to a
    /// word that was said.
    fn advance(&self, node: usize, token: usize) -> (usize, bool) {
        if let Some(c) = self.child(node, token) {
            return (c, false);
        }
        let next = self.child(ROOT, token).unwrap_or(ROOT);
        let glued = node != ROOT && self.inner.get(token).copied().unwrap_or(false);
        (next, !self.may_start(node) || glued)
    }
}

/// Where the decode is: what a rollback restores.
#[derive(Clone)]
struct At<S> {
    t: usize,
    emitted_here: usize,
    state: S,
    tokens: usize,
    node: usize,
}

/// Greedy TDT decoding over `valid` frames. `joint(t, prev, state)` returns
/// the token logits (`vocab_len` of them) followed by the duration logits,
/// and the decoder state after consuming `prev`.
pub fn decode<S: Clone>(
    valid: usize,
    vocab_len: usize,
    blank: usize,
    bias: &Bias,
    init: S,
    mut joint: impl FnMut(usize, usize, &S) -> Result<(Vec<f32>, S)>,
) -> Result<Vec<usize>> {
    let mut tokens: Vec<usize> = Vec::new();
    let mut at = At { t: 0, emitted_here: 0, state: init, tokens: 0, node: ROOT };
    // Before the first step in the current match whose token the bonus chose.
    let mut mark: Option<At<S>> = None;
    // What the bonus has cost the model's own choices since `mark`.
    let mut cost = 0.0f32;
    // The step after a rollback takes the model's own choice.
    let mut raw_next = false;
    loop {
        if at.t >= valid {
            // Ended inside a match the bonus started: give it back.
            match mark.take() {
                Some(m) if !bias.nodes[at.node].end || bias.too_costly(at.node, cost) => {
                    tokens.truncate(m.tokens);
                    at = m;
                    raw_next = true;
                    continue;
                }
                _ => break,
            }
        }
        let prev = tokens.last().copied().unwrap_or(blank);
        let (logits, new_state) = joint(at.t, prev, &at.state)?;
        if logits.len() <= vocab_len {
            bail!("joint output has no duration logits");
        }
        let raw = argmax(&logits[..vocab_len]);
        let token = if raw_next || bias.is_empty() { raw } else { bias.pick(at.node, &logits[..vocab_len], raw, blank, mark.is_some()) };
        let skip = argmax(&logits[vocab_len..]);
        raw_next = false;

        if token != blank {
            let (node, abandoned) = bias.advance(at.node, token);
            if abandoned {
                if let Some(m) = mark.take() {
                    tokens.truncate(m.tokens);
                    at = m;
                    raw_next = true;
                    continue;
                }
            }
            if node == ROOT || (bias.nodes[at.node].end && bias.child(at.node, token).is_none()) {
                // Outside a match there is nothing to give back, and a whole
                // phrase followed by a new word or punctuation stays, unless
                // it overruled the model by too much.
                if bias.too_costly(at.node, cost) {
                    if let Some(m) = mark.take() {
                        tokens.truncate(m.tokens);
                        at = m;
                        raw_next = true;
                        continue;
                    }
                }
                mark = None;
            }
            if token != raw && mark.is_none() {
                mark = Some(at.clone());
                cost = 0.0;
            }
            if token != raw {
                cost += logits[raw] - logits[token];
            }
            at.node = node;
            at.state = new_state;
            tokens.push(token);
            at.tokens = tokens.len();
            at.emitted_here += 1;
        }
        if skip > 0 {
            at.t += skip;
            at.emitted_here = 0;
        } else if token == blank || at.emitted_here >= MAX_SYMBOLS_PER_FRAME {
            at.t += 1;
            at.emitted_here = 0;
        }
    }
    Ok(tokens)
}

pub(crate) fn argmax(v: &[f32]) -> usize {
    let mut best = 0;
    for (i, &x) in v.iter().enumerate() {
        if x > v[best] {
            best = i;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    // Token ids of a tiny model.
    const BLK: usize = 0;
    const KUB: usize = 1; // "▁Kub"
    const ER: usize = 2; // "er"
    const NETES: usize = 3; // "netes"
    const CUBE: usize = 4; // "▁cube"
    const S: usize = 5; // "s"
    const ERN: usize = 6; // "ern"
    const ETES: usize = 7; // "etes"
    const DOT: usize = 8; // "."
    const V: usize = 9;

    fn vocab() -> Vec<String> {
        ["<blk>", "\u{2581}Kub", "er", "netes", "\u{2581}cube", "s", "ern", "etes", "."].iter().map(|s| s.to_string()).collect()
    }

    fn bias(phrases: &[&str]) -> Bias {
        Bias::new(phrases, &Pieces::new(&vocab()), Bonus { start: 2.0, next: 2.0, cost: f32::INFINITY })
    }

    /// A joint whose logits depend only on the step: `script[n]` is the
    /// (token, score) the model prefers at decode step `n` over everything
    /// else at 0, with a second choice when given. Every step advances one
    /// frame, so step `n` is frame `n`.
    fn run(bias: &Bias, script: &[&[(usize, f32)]]) -> Vec<usize> {
        decode(script.len(), V, BLK, bias, (), |t, _, _| {
            let mut logits = vec![0.0; V + 2];
            logits[BLK] = 1.0;
            for &(tok, score) in script[t] {
                logits[tok] = score;
            }
            logits[V + 1] = 1.0; // duration 1: one frame per step
            Ok((logits, ()))
        })
        .unwrap()
    }

    #[test]
    fn boosts_a_phrase_start_and_its_continuation() {
        // The model leans to "cube" and then "s", a little above the name.
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 2.0)], &[(S, 3.0), (ER, 2.0)], &[(NETES, 2.0)]];
        assert_eq!(run(&Bias::none(), script), vec![CUBE, S, NETES]);
        assert_eq!(run(&bias(&["Kubernetes"]), script), vec![KUB, ER, NETES]);
    }

    #[test]
    fn any_cut_of_the_phrase_into_pieces_is_boosted() {
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 2.0)], &[(S, 3.0), (ERN, 2.0)], &[(ETES, 2.0)]];
        assert_eq!(run(&bias(&["Kubernetes"]), script), vec![KUB, ERN, ETES]);
    }

    #[test]
    fn an_abandoned_partial_match_is_taken_back() {
        // The bonus wins the start, but the model never says the rest.
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 2.0)], &[(S, 5.0)], &[]];
        let plain = run(&Bias::none(), script);
        assert_eq!(plain, vec![CUBE, S]);
        assert_eq!(run(&bias(&["Kubernetes"]), script), plain);
    }

    #[test]
    fn a_whole_phrase_glued_to_the_rest_of_a_word_is_taken_back() {
        // "Kubernetes" is finished, but the model goes on with the word: "s".
        let script: &[&[(usize, f32)]] =
            &[&[(CUBE, 3.0), (KUB, 2.0)], &[(S, 3.0), (ER, 2.0)], &[(NETES, 2.0)], &[(S, 3.0)]];
        let plain = run(&Bias::none(), script);
        assert_eq!(plain, vec![CUBE, S, NETES, S]);
        assert_eq!(run(&bias(&["Kubernetes"]), script), plain);
    }

    #[test]
    fn a_match_cut_off_by_the_end_is_taken_back() {
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 2.0)], &[(ER, 0.5)]];
        assert_eq!(run(&bias(&["Kubernetes"]), script), vec![CUBE]);
    }

    #[test]
    fn the_rest_of_a_phrase_is_not_made_up_after_a_word_the_model_finished() {
        // The model writes "cube" itself and then hears silence, or ends the
        // sentence: neither the next word of "cube Kubernetes" nor the rest
        // of "cubes" is added.
        let quiet: &[&[(usize, f32)]] = &[&[(CUBE, 3.0)], &[(KUB, 0.5), (S, 0.5)], &[(ER, 0.5)], &[(NETES, 0.5)]];
        let stop: &[&[(usize, f32)]] = &[&[(CUBE, 3.0)], &[(DOT, 3.0), (KUB, 2.0), (S, 2.0)], &[]];
        for phrases in [["cube Kubernetes"], ["cubes"]] {
            assert_eq!(run(&bias(&phrases), quiet), vec![CUBE]);
            assert_eq!(run(&bias(&phrases), stop), vec![CUBE, DOT]);
        }
    }

    #[test]
    fn a_word_the_bonus_rewrote_is_finished_through_blank() {
        // The bonus turned "cube s" into "Kub er"; the model then leans to
        // blank, and "netes" still completes the name.
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 2.0)], &[(S, 3.0), (ER, 2.0)], &[(NETES, 0.5)]];
        assert_eq!(run(&bias(&["Kubernetes"]), script), vec![KUB, ER, NETES]);
    }

    #[test]
    fn a_phrase_that_overrules_the_model_by_too_much_is_taken_back() {
        // Each step alone is within the bonus, but the whole name costs the
        // model 1.9 + 1.9 + 0.9 over its 11 chars ("▁Kubernetes"); a cap of
        // 0.3 per char keeps the model's words, 0.5 lets the name through.
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 1.1)], &[(S, 3.0), (ER, 1.1)], &[(NETES, 0.1)]];
        let capped = |cost| run(&Bias::new(&["Kubernetes"], &Pieces::new(&vocab()), Bonus { start: 2.0, next: 2.0, cost }), script);
        assert_eq!(capped(0.3), run(&Bias::none(), script));
        assert_eq!(capped(0.5), vec![KUB, ER, NETES]);
    }

    #[test]
    fn blank_is_never_boosted() {
        // Blank itself gets no bonus over a spoken word.
        let script: &[&[(usize, f32)]] = &[&[(BLK, 0.0), (S, 0.5)]];
        assert_eq!(run(&bias(&["Kubernetes"]), script), vec![S]);
    }

    #[test]
    fn no_phrase_is_made_up_where_the_model_hears_no_word() {
        // The model narrowly prefers blank at every step (1.0 against 0.5),
        // as after the last word of a dictation: nothing is written.
        let script: &[&[(usize, f32)]] = &[&[(KUB, 0.5)], &[(ER, 0.5)], &[(NETES, 0.5)]];
        assert_eq!(run(&bias(&["Kubernetes"]), script), Vec::<usize>::new());
        // Nor does a start take over the inside of a word the model is writing.
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0)], &[(S, 3.0), (KUB, 2.5)], &[(NETES, 0.5)]];
        assert_eq!(run(&bias(&["Kubernetes"]), script), vec![CUBE, S]);
    }

    #[test]
    fn with_no_phrases_the_model_choice_stands() {
        let script: &[&[(usize, f32)]] = &[&[(CUBE, 3.0), (KUB, 2.9)], &[(S, 3.0), (ER, 2.9)], &[]];
        assert_eq!(run(&bias(&[]), script), run(&Bias::none(), script));
        assert_eq!(run(&bias(&[]), script), vec![CUBE, S]);
    }

    #[test]
    fn a_phrase_without_model_pieces_is_left_out() {
        assert!(bias(&["Zed"]).is_empty());
        assert!(!bias(&["Zed", "Kubernetes"]).is_empty());
    }
}
