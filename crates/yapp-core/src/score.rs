//! Word error rate: how far a transcript is from what was actually said.
//! Case and punctuation are ignored, so only the words count.

/// Words compared, lowercased with the punctuation around them dropped.
/// "Don't" stays one word.
pub fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|w| {
            w.trim_matches(|c: char| !c.is_alphanumeric())
                .chars()
                .filter(|c| c.is_alphanumeric() || matches!(c, '\'' | '’'))
                .map(|c| if c == '’' { '\'' } else { c })
                .flat_map(char::to_lowercase)
                .collect::<String>()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Errors (words substituted, dropped or added) and the number of words in
/// `expected`. The word error rate is errors / words.
pub fn errors(expected: &str, actual: &str) -> (usize, usize) {
    let e = words(expected);
    let a = words(actual);
    // Edit distance over words, one row at a time.
    let mut prev: Vec<usize> = (0..=a.len()).collect();
    for (i, ew) in e.iter().enumerate() {
        let mut row = vec![i + 1; a.len() + 1];
        for (j, aw) in a.iter().enumerate() {
            let swap = prev[j] + usize::from(ew != aw);
            row[j + 1] = swap.min(prev[j + 1] + 1).min(row[j] + 1);
        }
        prev = row;
    }
    (prev[a.len()], e.len())
}

/// Word error rate from 0.0 (perfect). Above 1.0 when words were added.
pub fn word_error_rate(expected: &str, actual: &str) -> f32 {
    let (errors, words) = errors(expected, actual);
    if words == 0 {
        return if errors == 0 { 0.0 } else { 1.0 };
    }
    errors as f32 / words as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_case_and_punctuation() {
        assert_eq!(errors("Testing, one two three.", "testing one two three"), (0, 4));
        assert_eq!(errors("Don't go.", "don’t go"), (0, 2));
    }

    #[test]
    fn counts_missing_wrong_and_extra_words() {
        assert_eq!(errors("testing one two three", "testing"), (3, 4));
        assert_eq!(errors("testing one two three", "testing one too three"), (1, 4));
        assert_eq!(errors("one two", "one two three"), (1, 2));
        assert_eq!(errors("one two", ""), (2, 2));
        assert!((word_error_rate("a b c d", "a b") - 0.5).abs() < 1e-6);
    }
}
