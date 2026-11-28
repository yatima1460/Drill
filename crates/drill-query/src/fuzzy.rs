#![forbid(unsafe_code)]
//! Tokenized fuzzy matching with CamelCase/punctuation boundaries, acronym initials, and bounded OSA.

use crate::normalization::normalized;

const MAX_FUZZY_QUERY_CHARS: usize = 64;

struct FilenameTokens {
    words: Vec<Vec<char>>,
    initials: Vec<char>,
}

struct OsaScratch {
    prev2: Vec<usize>,
    prev: Vec<usize>,
    curr: Vec<usize>,
}

impl OsaScratch {
    fn new() -> Self {
        Self {
            prev2: Vec::new(),
            prev: Vec::new(),
            curr: Vec::new(),
        }
    }

    /// Returns whether `word` is within `max_edits` Optimal String Alignment edits of `query`.
    fn within_distance(&mut self, word: &[char], query: &[char], max_edits: usize) -> bool {
        let w = word.len();
        let m = query.len();
        if w.abs_diff(m) > max_edits {
            return false;
        }
        let cols = m + 1;
        if self.curr.len() < cols {
            self.prev2.resize(cols, 0);
            self.prev.resize(cols, 0);
            self.curr.resize(cols, 0);
        }
        for (j, slot) in self.prev[..cols].iter_mut().enumerate() {
            *slot = j;
        }
        for i in 1..=w {
            self.curr[0] = i;
            let mut row_min = i;
            let b_curr = word[i - 1];
            for j in 1..=m {
                let a_curr = query[j - 1];
                let cost = usize::from(b_curr != a_curr);
                let mut best = (self.prev[j] + 1)
                    .min(self.curr[j - 1] + 1)
                    .min(self.prev[j - 1] + cost);
                if i > 1 && j > 1 && b_curr == query[j - 2] && word[i - 2] == a_curr {
                    best = best.min(self.prev2[j - 2] + 1);
                }
                self.curr[j] = best;
                row_min = row_min.min(best);
            }
            // Every transition into row i+1 (including transposition from prev) is >= row_min.
            if row_min > max_edits {
                return false;
            }
            std::mem::swap(&mut self.prev2, &mut self.prev);
            std::mem::swap(&mut self.prev, &mut self.curr);
        }
        self.prev[m] <= max_edits
    }
}

fn is_stripped_mark(c: char) -> bool {
    if c.is_ascii() {
        return false;
    }
    let mut buf = [0u8; 4];
    normalized(c.encode_utf8(&mut buf)).is_empty()
}

fn is_camel_boundary(prev: char, curr: char, next: Option<char>) -> bool {
    if !curr.is_uppercase() {
        return false;
    }
    if !prev.is_uppercase() {
        return true;
    }
    next.is_some_and(char::is_lowercase)
}

fn push_word(raw_slice: &str, out: &mut FilenameTokens) {
    let norm = normalized(raw_slice);
    let chars: Vec<char> = norm.chars().collect();
    if let Some(&first) = chars.first() {
        out.initials.push(first);
        out.words.push(chars);
    }
}

fn extract_tokens(raw_name: &str) -> FilenameTokens {
    let mut out = FilenameTokens {
        words: Vec::new(),
        initials: Vec::new(),
    };
    let mut chars = raw_name
        .char_indices()
        .filter(|&(_, c)| !is_stripped_mark(c))
        .peekable();
    let mut token_start: Option<usize> = None;
    let mut prev_char: Option<char> = None;

    while let Some((idx, curr)) = chars.next() {
        if !curr.is_alphanumeric() {
            if let Some(start) = token_start.take() {
                push_word(&raw_name[start..idx], &mut out);
            }
            prev_char = None;
            continue;
        }
        if let Some(start) = token_start {
            let next = chars.peek().map(|&(_, c)| c);
            if prev_char.is_some_and(|prev| is_camel_boundary(prev, curr, next)) {
                push_word(&raw_name[start..idx], &mut out);
                token_start = Some(idx);
            }
        } else {
            token_start = Some(idx);
        }
        prev_char = Some(curr);
    }

    if let Some(start) = token_start {
        push_word(&raw_name[start..], &mut out);
    }
    out
}

fn is_subsequence(needle: &[char], haystack: &[char]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let mut i = 0;
    for &c in haystack {
        if c == needle[i] {
            i += 1;
            if i == needle.len() {
                return true;
            }
        }
    }
    false
}

fn max_edits_for_len(m: usize) -> usize {
    match m {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ => m / 3,
    }
}

fn matches_single_token(token: &str, filename: &FilenameTokens, scratch: &mut OsaScratch) -> bool {
    let query_chars: Vec<char> = token.chars().collect();
    if query_chars.len() >= 2 && is_subsequence(&query_chars, &filename.initials) {
        return true;
    }
    let m = query_chars.len();
    let max_edits = max_edits_for_len(m);
    if max_edits == 0 || m > MAX_FUZZY_QUERY_CHARS {
        return false;
    }
    filename
        .words
        .iter()
        .any(|word| scratch.within_distance(word, &query_chars, max_edits))
}

/// Returns whether every normalized query token matches the filename.
pub(crate) fn matches_tokens(raw_name: &str, norm_name: &str, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    let mut extracted: Option<FilenameTokens> = None;
    let mut scratch = OsaScratch::new();
    tokens.iter().all(|token| {
        if norm_name.contains(token.as_str()) {
            return true;
        }
        let filename_tokens = extracted.get_or_insert_with(|| extract_tokens(raw_name));
        matches_single_token(token, filename_tokens, &mut scratch)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token_strings(raw_name: &str) -> (Vec<String>, Vec<char>) {
        let extracted = extract_tokens(raw_name);
        let words = extracted
            .words
            .into_iter()
            .map(|w| w.into_iter().collect())
            .collect();
        (words, extracted.initials)
    }

    #[test]
    fn tokenizes_separators_camelcase_acronyms_and_combining_marks() {
        assert_eq!(
            token_strings("XMLParser_v2Beta.txt"),
            (
                vec![
                    "xml".to_owned(),
                    "parser".to_owned(),
                    "v2".to_owned(),
                    "beta".to_owned(),
                    "txt".to_owned(),
                ],
                vec!['x', 'p', 'v', 'b', 't'],
            )
        );
        assert_eq!(
            token_strings("No\u{0302}te\u{0301}sReport.pdf"),
            (
                vec!["notes".to_owned(), "report".to_owned(), "pdf".to_owned()],
                vec!['n', 'r', 'p'],
            )
        );
    }

    #[test]
    fn bounded_osa_handles_all_edit_kinds_and_early_exit() {
        let mut scratch = OsaScratch::new();
        let word: Vec<char> = "report".chars().collect();
        for (query, max_edits, expected) in [
            ("repotr", 2, true),
            ("repport", 2, true),
            ("reprt", 2, true),
            ("repart", 2, true),
            ("repxyz", 2, false),
        ] {
            let q: Vec<char> = query.chars().collect();
            assert_eq!(
                scratch.within_distance(&word, &q, max_edits),
                expected,
                "{query:?}"
            );
        }
        let diet: Vec<char> = "diet".chars().collect();
        let tide: Vec<char> = "tide".chars().collect();
        assert!(!scratch.within_distance(&diet, &tide, 1));
        assert!(!scratch.within_distance(&diet, &tide, 2));
        assert!(scratch.within_distance(&diet, &tide, 3));

        // 1-char queries do not trigger acronym matching.
        assert!(!matches_tokens(
            "Quarterly.pdf",
            "quarterly.pdf",
            &["z".to_owned()]
        ));
    }
}
