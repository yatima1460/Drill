//! Search folds case, canonically decomposes filenames, and removes all Unicode marks.
use std::borrow::Cow;

// Each little-endian record holds inclusive u32 endpoints and a u16 UTF-8 offset and length.
const RANGES: &[[u8; 12]] = {
    let (records, remainder) = include_bytes!("normalization/ranges.bin").as_chunks();
    assert!(remainder.is_empty());
    records
};
const REPLACEMENTS: &str = include_str!("normalization/replacements.bin");

fn lookup_replacement(point: u32) -> Option<(usize, usize)> {
    let i = RANGES.partition_point(|r| u32::from_le_bytes(r[4..8].try_into().unwrap()) < point);
    let r = RANGES
        .get(i)
        .filter(|r| u32::from_le_bytes(r[..4].try_into().unwrap()) <= point)?;
    let offset = usize::from(u16::from_le_bytes(r[8..10].try_into().unwrap()));
    let len = usize::from(u16::from_le_bytes(r[10..12].try_into().unwrap()));
    Some((offset, len))
}

pub(crate) fn is_stripped_mark(c: char) -> bool {
    if c.is_ascii() {
        return false;
    }
    let mut lower = c.to_lowercase();
    let Some(first) = lower.next() else {
        return false;
    };
    lower.next().is_none() && lookup_replacement(u32::from(first)).is_some_and(|(_, len)| len == 0)
}

pub(crate) fn normalized(text: &str) -> Cow<'_, str> {
    if text.is_ascii() {
        return if text.bytes().any(|byte| byte.is_ascii_uppercase()) {
            Cow::Owned(text.to_ascii_lowercase())
        } else {
            Cow::Borrowed(text)
        };
    }
    // Keep whole-string lowercasing: the lowercase form of Greek sigma depends on context.
    let lowercase = text.to_lowercase();
    if lowercase.is_ascii() {
        return Cow::Owned(lowercase);
    }
    let mut output = String::with_capacity(lowercase.len());
    for c in lowercase.chars() {
        push_normalized(&mut output, c);
    }
    Cow::Owned(output)
}

pub(crate) fn push_normalized(output: &mut String, lowercase: char) {
    let point = u32::from(lowercase);
    if lowercase.is_ascii() {
        output.push(lowercase);
    } else if (0xAC00..=0xD7A3).contains(&point) {
        // UAX #15, Hangul syllable decomposition into leading, vowel and trailing jamo.
        let syllable = point - 0xAC00;
        output.push(char::from_u32(0x1100 + syllable / (21 * 28)).unwrap());
        output.push(char::from_u32(0x1161 + syllable / 28 % 21).unwrap());
        let trailing = syllable % 28;
        if trailing != 0 {
            output.push(char::from_u32(0x11A7 + trailing).unwrap());
        }
    } else if let Some((offset, len)) = lookup_replacement(point) {
        output.push_str(&REPLACEMENTS[offset..offset + len]);
    } else {
        output.push(lowercase);
    }
}

#[cfg(test)]
mod tests {
    use super::{normalized, Cow};

    #[test]
    fn folds_whole_strings_canonically_and_removes_all_mark_categories() {
        for (input, expected) in [
            ("NÔTÉS A\u{30a}", "notes a"),
            ("ΟΣ ΟΣΑ Ο\u{301}Σ", "ος οσα ος"),
            ("İstanbul", "istanbul"),
            ("x\u{315}\u{300}\u{93e}\u{20dd}\u{34f}", "x"),
            ("①ﬀ", "①ﬀ"),
            ("가각힣", "가각힣"),
            ("\u{16d6a}", "\u{16d63}\u{16d67}\u{16d67}"),
            ("\u{2f800}", "\u{4e3d}"),
        ] {
            assert_eq!(normalized(input), expected);
        }
    }

    #[test]
    fn ascii_fast_paths_borrow_lowercase_and_fold_uppercase() {
        assert!(matches!(
            normalized("readme.md"),
            Cow::Borrowed("readme.md")
        ));
        assert!(matches!(normalized(""), Cow::Borrowed("")));
        assert!(matches!(normalized("ReadMe.md"), Cow::Owned(ref folded) if folded == "readme.md"));
        assert!(matches!(normalized("a\u{0301}"), Cow::Owned(ref folded) if folded == "a"));
        assert!(matches!(normalized("\u{212a}"), Cow::Owned(ref folded) if folded == "k"));
    }
}
