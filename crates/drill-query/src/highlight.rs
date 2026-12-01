use super::{Matcher, PlainTokens, SearchQuery, Tokens};
use crate::normalization::{normalized, push_normalized};
use std::collections::HashSet;
use std::ops::Range;

impl SearchQuery {
    /// Return sorted, merged byte ranges in the original UTF-8 display name.
    /// Ranges describe matches supported by the displayed filename itself.
    pub fn highlight_ranges(&self, displayed_name: &str) -> Vec<Range<usize>> {
        match &self.0 {
            Matcher::Text {
                filename, tokens, ..
            } if !filename.is_empty() => match tokens {
                Tokens::Plain(tokens) if !displayed_name.is_ascii() => {
                    let (name, source) = normalized_with_source(displayed_name);
                    text_ranges(tokens, filename, &name, displayed_name.len(), |range| {
                        let first =
                            source.partition_point(|entry| entry.normalized_end <= range.start);
                        let last = source.partition_point(|entry| entry.normalized_end < range.end);
                        source[first].original.start..source[last].original.end
                    })
                }
                Tokens::Plain(tokens) => text_ranges(
                    tokens,
                    filename,
                    &normalized(displayed_name),
                    displayed_name.len(),
                    |range| range,
                ),
                Tokens::Fuzzy(_) if normalized(displayed_name) == filename.as_str() => {
                    one_range(0..displayed_name.len())
                }
                Tokens::Fuzzy(_) => Vec::new(),
            },
            Matcher::Regex(regex) => merge_sorted(
                regex
                    .find_iter(displayed_name)
                    .filter(|m| !m.is_empty())
                    .map(|m| m.range()),
            ),
            _ => Vec::new(),
        }
    }
}

impl PlainTokens {
    fn highlight_tokens(&self) -> impl Iterator<Item = &str> {
        // Keep traversal on the original token list. Prepare distinct indices
        // once, when a frontend first needs literal highlight ranges.
        self.distinct
            .get_or_init(|| {
                let mut seen = HashSet::new();
                self.literals
                    .iter()
                    .enumerate()
                    .filter(|(_, token)| seen.insert(token.as_str()))
                    .map(|(index, _)| index)
                    .collect()
            })
            .iter()
            .map(|&index| self.literals[index].as_str())
    }
}

fn one_range(range: Range<usize>) -> Vec<Range<usize>> {
    std::iter::once(range).collect()
}

fn text_ranges(
    tokens: &PlainTokens,
    exact: &str,
    name: &str,
    original_len: usize,
    project: impl Fn(Range<usize>) -> Range<usize>,
) -> Vec<Range<usize>> {
    if name == exact {
        return one_range(0..original_len);
    }
    // At a given start only the furthest end can affect the union. One slot
    // per normalized byte bounds bookkeeping even for many overlapping tokens.
    let mut ends = vec![0; name.len()];
    for token in tokens.highlight_tokens() {
        let Some(mut start) = name.find(token) else {
            return Vec::new();
        };
        let step = token.chars().next().unwrap().len_utf8();
        loop {
            ends[start] = ends[start].max(start + token.len());
            // Advance from the start to include overlapping occurrences, such as "ana" in "banana".
            let next = start + step;
            let Some(offset) = name[next..].find(token) else {
                break;
            };
            start = next + offset;
        }
    }
    merge_sorted(
        ends.into_iter()
            .enumerate()
            .filter(|&(_, end)| end != 0)
            .map(|(start, end)| project(start..end)),
    )
}

fn merge_sorted(ranges: impl IntoIterator<Item = Range<usize>>) -> Vec<Range<usize>> {
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut().filter(|last| range.start <= last.end) {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

struct SourceRange {
    normalized_end: usize,
    original: Range<usize>,
}

fn normalized_with_source(name: &str) -> (String, Vec<SourceRange>) {
    let lowercase = name.to_lowercase();
    let mut folded = lowercase.chars();
    let mut output = String::with_capacity(lowercase.len());
    let mut ranges: Vec<SourceRange> = Vec::new();
    for (start, original) in name.char_indices() {
        let end = start + original.len_utf8();
        let before = output.len();
        // Whole-string lowercase keeps the contextual form of Greek sigma. Its
        // contextual substitution has the same length in scalars as the isolated form.
        for _ in original.to_lowercase() {
            push_normalized(&mut output, folded.next().unwrap());
        }
        if output.len() != before {
            ranges.push(SourceRange {
                normalized_end: output.len(),
                original: start..end,
            });
        } else if let Some(previous) = ranges.last_mut() {
            // A removed combining mark remains part of its preceding source character.
            previous.original.end = end;
        }
    }
    (output, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_ranges_are_complete_sorted_and_merged() {
        assert_eq!(
            SearchQuery::parse("jo").highlight_ranges("Joe"),
            one_range(0..2)
        );
        assert_eq!(
            SearchQuery::parse("ana").highlight_ranges("banana"),
            one_range(1..6)
        );
        assert_eq!(
            SearchQuery::parse("jo notes").highlight_ranges("Notes, Jojo.txt"),
            [0..5, 7..11]
        );
        assert_eq!(
            SearchQuery::parse("jo notes").highlight_ranges("Jo Notes"),
            one_range(0..8)
        );
        assert!(SearchQuery::parse("jo notes")
            .highlight_ranges("Jo.txt")
            .is_empty());
        assert!(SearchQuery::parse(" ")
            .highlight_ranges("Jo.txt")
            .is_empty());
    }

    #[test]
    fn pasted_literals_reuse_distinct_tokens_and_merge_overlapping_matches() {
        let mut input = "a ".repeat(10_000);
        let name = "a".repeat(255);
        for len in 2..name.len() {
            input.push_str(&name[..len]);
            input.push(' ');
        }
        let query = SearchQuery::parse(&input);
        let Matcher::Text {
            tokens: Tokens::Plain(tokens),
            ..
        } = &query.0
        else {
            panic!("expected literal tokens");
        };

        assert!(query.classify(&name).is_some());
        assert!(tokens.distinct.get().is_none());
        assert_eq!(query.highlight_ranges(&name), one_range(0..name.len()));
        assert_eq!(tokens.distinct.get().unwrap().len(), name.len() - 1);
        assert_eq!(query.highlight_ranges(&name), one_range(0..name.len()));
    }

    #[test]
    fn unicode_matches_keep_original_spelling_and_utf8_bounds() {
        for (input, query, expected) in [
            ("🎵 Jôhanna.txt", "jo", "Jô"),
            ("🎵 Jo\u{302}\u{301}hanna.txt", "jo", "Jo\u{302}\u{301}"),
            ("xJÖ.txt", "ö", "Ö"),
            ("xİstanbul", "i", "İ"),
            ("ΟΣ .txt", "ος", "ΟΣ"),
            ("ΟΣΑ.txt", "οσ", "ΟΣ"),
            ("🎵각.md", "ᆨ", "각"),
            ("🎵각.md", "각", "각"),
            ("a\u{16d6a}b", "\u{16d67}", "\u{16d6a}"),
        ] {
            let query = SearchQuery::parse(query);
            assert!(query.classify(input).is_some());
            let start = input.find(expected).unwrap();
            assert_eq!(
                query.highlight_ranges(input),
                one_range(start..start + expected.len())
            );
        }
    }

    #[test]
    fn nonliteral_syntax_uses_only_concrete_display_ranges() {
        assert_eq!(
            SearchQuery::parse("regex:^|é|\\d+").highlight_ranges("🎵 Café 42"),
            [8..10, 11..13]
        );
        assert_eq!(
            SearchQuery::parse("fuzzy:jô").highlight_ranges("Jo"),
            one_range(0..2)
        );
        for query in ["fuzzy:jo", "glob:**/Jo.txt", "Jo*", "regex:$", "regex:["] {
            assert!(SearchQuery::parse(query)
                .highlight_ranges("Jo.txt")
                .is_empty());
        }
    }
}
