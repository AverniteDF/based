//! GTK-free line sorting, reversing, and deduplication.
//!
//! Operates on GTK-compatible logical lines ([`super::textlines`]), preserving
//! literal tabs and slot line endings (so a missing trailing newline at the end
//! of the target range never moves into the middle of the text).

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashSet;
use std::ops::RangeInclusive;

use super::textlines;

/// Line ordering or deduplication operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    /// Case-insensitive ascending order, tie-breaking by exact text.
    Ascending,
    /// Case-insensitive descending order (exact reverse of [`Self::Ascending`]).
    Descending,
    /// Unicode code-point (case-sensitive) ascending order.
    CaseSensitiveAscending,
    /// Unicode code-point (case-sensitive) descending order.
    CaseSensitiveDescending,
    /// Case-insensitive natural/numeric ascending order.
    NaturalAscending,
    /// Case-insensitive natural/numeric descending order.
    NaturalDescending,
    /// Reverse the order of the target lines.
    Reverse,
    /// Remove duplicate lines (exact match), keeping the first occurrence.
    RemoveDuplicates,
}

/// Replacement range and text produced by [`sort_lines`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortReplacement {
    /// Start character offset in the full document.
    pub start_char: usize,
    /// End character offset in the full document.
    pub end_char: usize,
    /// Replacement text covering the target lines.
    pub replacement: String,
    /// Number of duplicate lines removed (non-zero only for [`SortMode::RemoveDuplicates`]).
    pub removed_duplicates: usize,
}

/// Transform lines in `lines` (0-based inclusive GTK line indices, or the
/// whole document when `None`) according to `mode`.
///
/// Returns `None` when the target range has fewer than two lines or when the
/// output is byte-identical to the input.
pub fn sort_lines(
    text: &str,
    lines: Option<RangeInclusive<usize>>,
    mode: SortMode,
) -> Option<SortReplacement> {
    if text.is_empty() {
        return None;
    }

    let all: Vec<&str> = textlines::split_inclusive(text);
    if all.len() < 2 {
        return None;
    }

    let (start_line, end_line) = match lines {
        Some(range) => {
            let start = *range.start();
            let end = (*range.end()).min(all.len() - 1);
            if start >= end {
                return None;
            }
            (start, end)
        }
        None => (0, all.len() - 1),
    };

    let start_byte: usize = all[..start_line].iter().map(|line| line.len()).sum();
    let original_len: usize = all[start_line..=end_line]
        .iter()
        .map(|line| line.len())
        .sum();
    let original = &text[start_byte..start_byte + original_len];

    let target = &all[start_line..=end_line];
    let mut contents: Vec<&str> = Vec::with_capacity(target.len());
    let mut eols: Vec<&str> = Vec::with_capacity(target.len());
    for &line in target {
        let (content, eol) = split_line_eol(line);
        contents.push(content);
        eols.push(eol);
    }

    let mut out = String::with_capacity(original.len());
    let mut removed_duplicates = 0;

    match mode {
        SortMode::RemoveDuplicates => {
            let mut seen = HashSet::with_capacity(contents.len());
            let mut kept: Vec<(&str, &str)> = Vec::with_capacity(contents.len());
            for (&content, &eol) in contents.iter().zip(eols.iter()) {
                if seen.insert(content) {
                    kept.push((content, eol));
                } else {
                    removed_duplicates += 1;
                }
            }
            if removed_duplicates == 0 {
                return None;
            }
            let last_slot_eol = eols.last().copied().unwrap_or("");
            let last_idx = kept.len() - 1;
            for (idx, (content, eol)) in kept.into_iter().enumerate() {
                out.push_str(content);
                if idx == last_idx {
                    out.push_str(last_slot_eol);
                } else {
                    out.push_str(eol);
                }
            }
        }
        SortMode::Reverse => {
            contents.reverse();
            for (content, eol) in contents.iter().zip(eols.iter()) {
                out.push_str(content);
                out.push_str(eol);
            }
        }
        SortMode::Ascending => {
            sort_with_lowercase_key(&mut contents, false, false);
            push_lines_with_eols(&mut out, &contents, &eols);
        }
        SortMode::Descending => {
            sort_with_lowercase_key(&mut contents, true, false);
            push_lines_with_eols(&mut out, &contents, &eols);
        }
        SortMode::CaseSensitiveAscending => {
            contents.sort();
            push_lines_with_eols(&mut out, &contents, &eols);
        }
        SortMode::CaseSensitiveDescending => {
            contents.sort_by(|a, b| b.cmp(a));
            push_lines_with_eols(&mut out, &contents, &eols);
        }
        SortMode::NaturalAscending => {
            sort_with_lowercase_key(&mut contents, false, true);
            push_lines_with_eols(&mut out, &contents, &eols);
        }
        SortMode::NaturalDescending => {
            sort_with_lowercase_key(&mut contents, true, true);
            push_lines_with_eols(&mut out, &contents, &eols);
        }
    }

    if out == original {
        return None;
    }

    let start_char = text[..start_byte].chars().count();
    let end_char = start_char + original.chars().count();
    Some(SortReplacement {
        start_char,
        end_char,
        replacement: out,
        removed_duplicates,
    })
}

fn split_line_eol(line: &str) -> (&str, &str) {
    match textlines::next_break(line, 0) {
        Some((pos, _)) => (&line[..pos], &line[pos..]),
        None => (line, ""),
    }
}

fn push_lines_with_eols(out: &mut String, contents: &[&str], eols: &[&str]) {
    for (content, eol) in contents.iter().zip(eols.iter()) {
        out.push_str(content);
        out.push_str(eol);
    }
}

fn lowercase_key(s: &str) -> Cow<'_, str> {
    if s.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(s.to_lowercase())
    }
}

/// Precompute lowercased sort keys once per line so case-insensitive and
/// natural sorts share identical Unicode case folding and avoid repeated
/// folding inside `sort_by`.
fn sort_with_lowercase_key(contents: &mut [&str], descending: bool, natural: bool) {
    let mut keyed: Vec<(Cow<'_, str>, &str)> =
        contents.iter().map(|&s| (lowercase_key(s), s)).collect();
    keyed.sort_by(|(ak, a), (bk, b)| {
        let ord = if natural {
            cmp_natural_lowercased(ak, bk).then_with(|| a.cmp(b))
        } else {
            ak.cmp(bk).then_with(|| a.cmp(b))
        };
        if descending { ord.reverse() } else { ord }
    });
    for (dst, (_, src)) in contents.iter_mut().zip(keyed) {
        *dst = src;
    }
}

/// Compare two already-lowercased strings in natural order, comparing runs of
/// ASCII digits numerically without risking integer overflow.
fn cmp_natural_lowercased(a: &str, b: &str) -> Ordering {
    let mut ai = 0;
    let mut bi = 0;
    let ab = a.as_bytes();
    let bb = b.as_bytes();

    while ai < ab.len() && bi < bb.len() {
        let a_is_digit = ab[ai].is_ascii_digit();
        let b_is_digit = bb[bi].is_ascii_digit();

        if a_is_digit && b_is_digit {
            let a_end = take_digits(ab, ai);
            let b_end = take_digits(bb, bi);
            let a_digits = &ab[ai..a_end];
            let b_digits = &bb[bi..b_end];
            match cmp_digit_runs(a_digits, b_digits) {
                Ordering::Equal => {
                    ai = a_end;
                    bi = b_end;
                    continue;
                }
                ord => return ord,
            }
        }

        let a_char = a[ai..].chars().next().unwrap();
        let b_char = b[bi..].chars().next().unwrap();
        match a_char.cmp(&b_char) {
            Ordering::Equal => {
                ai += a_char.len_utf8();
                bi += b_char.len_utf8();
            }
            ord => return ord,
        }
    }

    (ai < ab.len()).cmp(&(bi < bb.len()))
}

fn take_digits(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    i
}

fn cmp_digit_runs(a: &[u8], b: &[u8]) -> Ordering {
    let a_trim = trim_leading_zeros(a);
    let b_trim = trim_leading_zeros(b);
    a_trim
        .len()
        .cmp(&b_trim.len())
        .then_with(|| a_trim.cmp(b_trim))
        // Tie-break equal numeric values by raw length so `01` < `001` is deterministic.
        .then_with(|| a.len().cmp(&b.len()))
}

fn trim_leading_zeros(digits: &[u8]) -> &[u8] {
    let first_nonzero = digits
        .iter()
        .position(|&b| b != b'0')
        .unwrap_or(digits.len());
    &digits[first_nonzero..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, lines: Option<RangeInclusive<usize>>, mode: SortMode) -> String {
        let Some(rep) = sort_lines(text, lines, mode) else {
            return text.to_string();
        };
        let mut chars: Vec<char> = text.chars().collect();
        chars.splice(rep.start_char..rep.end_char, rep.replacement.chars());
        chars.into_iter().collect()
    }

    #[test]
    fn ascending_and_descending_case_insensitive_with_tie_break() {
        let text = "banana\nApple\napple\nCherry\n";
        assert_eq!(
            apply(text, None, SortMode::Ascending),
            "Apple\napple\nbanana\nCherry\n"
        );
        assert_eq!(
            apply(text, None, SortMode::Descending),
            "Cherry\nbanana\napple\nApple\n"
        );
    }

    #[test]
    fn case_sensitive_ascending_and_descending() {
        let text = "banana\nApple\napple\nCherry\n";
        assert_eq!(
            apply(text, None, SortMode::CaseSensitiveAscending),
            "Apple\nCherry\napple\nbanana\n"
        );
        assert_eq!(
            apply(text, None, SortMode::CaseSensitiveDescending),
            "banana\napple\nCherry\nApple\n"
        );
    }

    #[test]
    fn natural_sort_handles_numbers_and_large_digits() {
        let text =
            "item10\nitem2\nitem1\nitem01\nitem100000000000000000000\nitem99999999999999999999\n";
        assert_eq!(
            apply(text, None, SortMode::NaturalAscending),
            "item1\nitem01\nitem2\nitem10\nitem99999999999999999999\nitem100000000000000000000\n"
        );
        assert_eq!(
            apply(text, None, SortMode::NaturalDescending),
            "item100000000000000000000\nitem99999999999999999999\nitem10\nitem2\nitem01\nitem1\n"
        );
    }

    #[test]
    fn reverse_and_preserves_missing_trailing_newline() {
        let text = "one\ntwo\nthree";
        assert_eq!(apply(text, None, SortMode::Reverse), "three\ntwo\none");
    }

    #[test]
    fn crlf_and_lone_cr_and_u2029_preserved() {
        let text = "c\r\na\rb\u{2029}d";
        assert_eq!(apply(text, None, SortMode::Ascending), "a\r\nb\rc\u{2029}d");
    }

    #[test]
    fn selection_range_only_sorts_touched_lines() {
        let text = "keep-top\nc\na\nb\nkeep-bottom\n";
        assert_eq!(
            apply(text, Some(1..=3), SortMode::Ascending),
            "keep-top\na\nb\nc\nkeep-bottom\n"
        );
    }

    #[test]
    fn remove_duplicates_preserves_first_and_trailing_newline_state() {
        let text = "b\na\nb\nc\na";
        let rep = sort_lines(text, None, SortMode::RemoveDuplicates).unwrap();
        assert_eq!(rep.removed_duplicates, 2);
        assert_eq!(apply(text, None, SortMode::RemoveDuplicates), "b\na\nc");

        let with_nl = "b\na\nb\n";
        assert_eq!(apply(with_nl, None, SortMode::RemoveDuplicates), "b\na\n");
    }

    #[test]
    fn noop_returns_none() {
        assert_eq!(sort_lines("", None, SortMode::Ascending), None);
        assert_eq!(sort_lines("single\n", None, SortMode::Ascending), None);
        assert_eq!(sort_lines("a\nb\nc\n", None, SortMode::Ascending), None);
        assert_eq!(
            sort_lines("a\nb\nc\n", Some(1..=1), SortMode::Reverse),
            None
        );
        assert_eq!(
            sort_lines("a\nb\nc\n", None, SortMode::RemoveDuplicates),
            None
        );
    }

    #[test]
    fn literal_tabs_are_preserved() {
        let text = "\tb\n\ta\n";
        assert_eq!(apply(text, None, SortMode::Ascending), "\ta\n\tb\n");
    }
}
