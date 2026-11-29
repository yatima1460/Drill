//! Tokenized fuzzy matching with CamelCase/punctuation boundaries, acronym initials, and bounded OSA.

use crate::normalization::{is_stripped_mark, normalized};

const MAX_FUZZY_QUERY_CHARS: usize = 64;
const MAX_FUZZY_EDITS: usize = MAX_FUZZY_QUERY_CHARS / 3;
const MAX_FUZZY_WORD_CHARS: usize = MAX_FUZZY_QUERY_CHARS + MAX_FUZZY_EDITS;
const OSA_ROW_CAP: usize = MAX_FUZZY_QUERY_CHARS + 1;

pub(crate) struct FuzzyToken {
    norm: String,
    chars: Vec<char>,
    sub_tokens: Vec<FuzzySubToken>,
}

struct FuzzySubToken {
    norm: String,
    chars: Vec<char>,
}

struct FilenameTokens {
    words: Vec<Vec<char>>,
    initials: Vec<char>,
}

struct OsaScratch {
    rows: [[u8; OSA_ROW_CAP]; 3],
}

impl OsaScratch {
    fn new() -> Self {
        Self {
            rows: [[0; OSA_ROW_CAP]; 3],
        }
    }

    /// Returns whether `word` is within `max_edits` Optimal String Alignment edits of `query`.
    fn within_distance(&mut self, word: &[char], query: &[char], max_edits: usize) -> bool {
        let w = word.len();
        let m = query.len();
        if m > MAX_FUZZY_QUERY_CHARS || w.abs_diff(m) > max_edits {
            return false;
        }
        let max_edits_u8 = u8::try_from(max_edits).unwrap_or(u8::MAX);
        let (mut prev2_idx, mut prev_idx, mut curr_idx) = (0_usize, 1_usize, 2_usize);
        for (j, slot) in self.rows[prev_idx][..=m].iter_mut().enumerate() {
            *slot = j as u8;
        }
        for i in 1..=w {
            let row_start = u8::try_from(i).unwrap_or(u8::MAX);
            self.rows[curr_idx][0] = row_start;
            let mut row_min = row_start;
            let b_curr = word[i - 1];
            for j in 1..=m {
                let a_curr = query[j - 1];
                let del = self.rows[prev_idx][j].saturating_add(1);
                let ins = self.rows[curr_idx][j - 1].saturating_add(1);
                let sub = self.rows[prev_idx][j - 1].saturating_add(u8::from(b_curr != a_curr));
                let mut best = del.min(ins).min(sub);
                if i > 1 && j > 1 && b_curr == query[j - 2] && word[i - 2] == a_curr {
                    best = best.min(self.rows[prev2_idx][j - 2].saturating_add(1));
                }
                self.rows[curr_idx][j] = best;
                row_min = row_min.min(best);
            }
            // Every transition into row i+1 (including transposition from prev) is >= row_min.
            if row_min > max_edits_u8 {
                return false;
            }
            (prev2_idx, prev_idx, curr_idx) = (prev_idx, curr_idx, prev2_idx);
        }
        self.rows[prev_idx][m] <= max_edits_u8
    }
}

fn within_str_distance(
    scratch: &mut OsaScratch,
    word: &str,
    query: &[char],
    max_edits: usize,
) -> bool {
    let m = query.len();
    if m > MAX_FUZZY_QUERY_CHARS {
        return false;
    }
    if word.is_ascii() && word.len().abs_diff(m) > max_edits {
        return false;
    }
    let max_len = m + max_edits;
    let mut buf = ['\0'; MAX_FUZZY_WORD_CHARS];
    let mut w = 0;
    for c in word.chars() {
        if w >= max_len {
            return false;
        }
        buf[w] = c;
        w += 1;
    }
    scratch.within_distance(&buf[..w], query, max_edits)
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
    if needle.len() > haystack.len() {
        return false;
    }
    let mut needle = needle.iter().copied();
    let Some(mut target) = needle.next() else {
        return true;
    };
    for &c in haystack {
        if c == target {
            let Some(next) = needle.next() else {
                return true;
            };
            target = next;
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

/// Precomputes normalized query tokens, character slices, and separator sub-tokens for fuzzy matching.
///
/// Sub-tokens split strictly on non-alphanumeric separators of the already-normalized query so
/// fuzzy matching remains invariant under query casing changes.
pub(crate) fn parse_tokens(norm_query: &str) -> Vec<FuzzyToken> {
    norm_query
        .split_whitespace()
        .map(|norm_word| {
            let chars: Vec<char> = norm_word.chars().collect();
            let parts: Vec<&str> = norm_word
                .split(|c: char| !c.is_alphanumeric())
                .filter(|part| !part.is_empty())
                .collect();
            let sub_tokens = if parts.len() >= 2 {
                parts
                    .into_iter()
                    .map(|part| FuzzySubToken {
                        norm: part.to_owned(),
                        chars: part.chars().collect(),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            FuzzyToken {
                norm: norm_word.to_owned(),
                chars,
                sub_tokens,
            }
        })
        .collect()
}

fn matches_core(
    norm: &str,
    chars: &[char],
    raw_name: &str,
    norm_name: &str,
    extracted: &mut Option<FilenameTokens>,
    scratch: &mut Option<OsaScratch>,
) -> bool {
    if norm_name.contains(norm) {
        return true;
    }
    let filename = extracted.get_or_insert_with(|| extract_tokens(raw_name));
    if chars.len() >= 2 && is_subsequence(chars, &filename.initials) {
        return true;
    }
    if filename.words.iter().any(|word| word.as_slice() == chars) {
        return true;
    }
    let m = chars.len();
    let max_edits = max_edits_for_len(m);
    if max_edits == 0 || m > MAX_FUZZY_QUERY_CHARS {
        return false;
    }
    let scratch = scratch.get_or_insert_with(OsaScratch::new);
    if filename
        .words
        .iter()
        .any(|word| scratch.within_distance(word, chars, max_edits))
    {
        return true;
    }
    norm_name.split_whitespace().any(|word| {
        within_str_distance(scratch, word, chars, max_edits)
            || word.rsplit_once('.').is_some_and(|(stem, _)| {
                !stem.is_empty() && within_str_distance(scratch, stem, chars, max_edits)
            })
    })
}

fn matches_token(
    token: &FuzzyToken,
    raw_name: &str,
    norm_name: &str,
    extracted: &mut Option<FilenameTokens>,
    scratch: &mut Option<OsaScratch>,
) -> bool {
    if matches_core(
        &token.norm,
        &token.chars,
        raw_name,
        norm_name,
        extracted,
        scratch,
    ) {
        return true;
    }
    !token.sub_tokens.is_empty()
        && token.sub_tokens.iter().all(|sub| {
            matches_core(
                &sub.norm, &sub.chars, raw_name, norm_name, extracted, scratch,
            )
        })
}

/// Returns whether every precomputed fuzzy query token matches the filename.
pub(crate) fn matches_tokens(raw_name: &str, norm_name: &str, tokens: &[FuzzyToken]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    let mut extracted: Option<FilenameTokens> = None;
    let mut scratch: Option<OsaScratch> = None;
    tokens
        .iter()
        .all(|token| matches_token(token, raw_name, norm_name, &mut extracted, &mut scratch))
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
    fn bounded_osa_handles_all_edit_kinds_boundary_thresholds_and_early_exit() {
        let mut scratch = OsaScratch::new();
        let word: Vec<char> = "report".chars().collect();
        for (query, max_edits, expected) in [
            ("repotr", 2, true),
            ("rpeotr", 2, true),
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

        // Adjacent transposition with max_edits = 1 (ordinary Levenshtein distance is 2).
        let note: Vec<char> = "note".chars().collect();
        let noet: Vec<char> = "noet".chars().collect();
        assert!(scratch.within_distance(&note, &noet, 1));

        // Exact boundary w.abs_diff(m) == max_edits succeeds, > max_edits fails.
        let notes: Vec<char> = "notes".chars().collect();
        let nots: Vec<char> = "nots".chars().collect();
        let not_word: Vec<char> = "not".chars().collect();
        assert!(scratch.within_distance(&notes, &nots, 1));
        assert!(!scratch.within_distance(&notes, &not_word, 1));

        let diet: Vec<char> = "diet".chars().collect();
        let tide: Vec<char> = "tide".chars().collect();
        assert!(!scratch.within_distance(&diet, &tide, 1));
        assert!(!scratch.within_distance(&diet, &tide, 2));
        assert!(scratch.within_distance(&diet, &tide, 3));

        // Subsequence helper handles empty and multi-char needles cleanly.
        assert!(is_subsequence(&[], &['a']));
        assert!(is_subsequence(&['q', 'p'], &['q', 'f', 'r', 'p']));
        assert!(!is_subsequence(&['q', 'z'], &['q', 'f', 'r', 'p']));

        // 1-char non-matching query returns false.
        let tokens = parse_tokens("z");
        assert!(!matches_tokens("Quarterly.pdf", "quarterly.pdf", &tokens));
    }
}
