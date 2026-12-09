//! Plain-text paragraph wrapping and unwrapping.
//!
//! Operates on GTK-compatible logical lines ([`super::textlines`]): paragraphs
//! are runs of non-blank lines separated by blank lines (empty or ASCII spaces
//! and tabs only). Literal tabs are preserved verbatim; column width expands
//! tabs using the configured tab width for measurement only.

use std::ops::RangeInclusive;

use super::textlines;
use super::textstats::{self, LineEnding};

pub const DEFAULT_MAX_WIDTH: u32 = 80;
pub const MIN_MAX_WIDTH: u32 = 1;
pub const MAX_MAX_WIDTH: u32 = 9999;

/// Replacement range and text produced by [`wrap_lines`] or [`unwrap_lines`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrapReplacement {
    /// Start character offset in the full document.
    pub start_char: usize,
    /// End character offset in the full document.
    pub end_char: usize,
    /// Replacement text covering the target lines.
    pub replacement: String,
}

/// Hard-wrap paragraphs within `lines` (0-based inclusive GTK line indices, or
/// the whole document when `None`) to at most `max_width` columns.
///
/// Preserves each paragraph's leading indentation (first line's indentation on
/// line 1, second line's indentation on continuation lines when a paragraph has
/// multiple lines) and preserves blank lines and line-ending style.
///
/// Returns `None` when `max_width == 0`, the target range is empty, or the
/// output is byte-identical to the input.
pub fn wrap_lines(
    text: &str,
    lines: Option<RangeInclusive<usize>>,
    max_width: usize,
    tab_width: usize,
) -> Option<WrapReplacement> {
    if max_width == 0 || text.is_empty() {
        return None;
    }
    let slice = target_slice(text, lines)?;
    let doc_eol = textstats::detect_line_ending(text);

    let mut out = String::with_capacity(slice.original.len());
    for_each_paragraph(&slice.lines, |segment| match segment {
        Segment::Blank(line) => out.push_str(line),
        Segment::Paragraph(para) => {
            let break_str = paragraph_break(doc_eol, para);
            wrap_paragraph(para, max_width, tab_width, break_str, &mut out);
        }
    });

    if out == slice.original {
        return None;
    }
    Some(WrapReplacement {
        start_char: slice.start_char,
        end_char: slice.end_char,
        replacement: out,
    })
}

/// Remove hard line breaks inside paragraphs within `lines` (0-based inclusive
/// GTK line indices, or the whole document when `None`), leaving blank lines
/// and each paragraph's leading indentation intact.
///
/// Returns `None` when the target range is empty or no line breaks would be
/// removed.
pub fn unwrap_lines(text: &str, lines: Option<RangeInclusive<usize>>) -> Option<WrapReplacement> {
    if text.is_empty() {
        return None;
    }
    let slice = target_slice(text, lines)?;

    let mut out = String::with_capacity(slice.original.len());
    for_each_paragraph(&slice.lines, |segment| match segment {
        Segment::Blank(line) => out.push_str(line),
        Segment::Paragraph(para) => unwrap_paragraph(para, &mut out),
    });

    if out == slice.original {
        return None;
    }
    Some(WrapReplacement {
        start_char: slice.start_char,
        end_char: slice.end_char,
        replacement: out,
    })
}

struct TargetSlice<'a> {
    lines: Vec<&'a str>,
    original: &'a str,
    start_char: usize,
    end_char: usize,
}

fn target_slice<'a>(
    text: &'a str,
    range: Option<RangeInclusive<usize>>,
) -> Option<TargetSlice<'a>> {
    let all: Vec<&'a str> = textlines::split_inclusive(text);
    if all.is_empty() {
        return None;
    }
    let (start_line, end_line) = match range {
        Some(r) => {
            let start = *r.start();
            let end = (*r.end()).min(all.len() - 1);
            if start > end {
                return None;
            }
            (start, end)
        }
        None => (0, all.len() - 1),
    };

    let start_byte: usize = all[..start_line].iter().map(|l| l.len()).sum();
    let target_len: usize = all[start_line..=end_line].iter().map(|l| l.len()).sum();
    let start_char: usize = all[..start_line].iter().map(|l| l.chars().count()).sum();
    let target_chars: usize = all[start_line..=end_line]
        .iter()
        .map(|l| l.chars().count())
        .sum();

    Some(TargetSlice {
        lines: all[start_line..=end_line].to_vec(),
        original: &text[start_byte..start_byte + target_len],
        start_char,
        end_char: start_char + target_chars,
    })
}

enum Segment<'a, 'b> {
    Blank(&'a str),
    Paragraph(&'b [&'a str]),
}

fn for_each_paragraph<'a, 'b>(lines: &'b [&'a str], mut visit: impl FnMut(Segment<'a, 'b>)) {
    let mut index = 0;
    while index < lines.len() {
        if is_blank_line(lines[index]) {
            visit(Segment::Blank(lines[index]));
            index += 1;
        } else {
            let start = index;
            while index < lines.len() && !is_blank_line(lines[index]) {
                index += 1;
            }
            visit(Segment::Paragraph(&lines[start..index]));
        }
    }
}

fn is_blank_line(line: &str) -> bool {
    textlines::content(line)
        .bytes()
        .all(|b| b == b' ' || b == b'\t')
}

fn leading_ws(content: &str) -> &str {
    let len = content
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    &content[..len]
}

fn terminator(line: &str) -> &str {
    let content_len = textlines::content(line).len();
    &line[content_len..]
}

fn paragraph_break<'a>(doc_eol: LineEnding, para: &[&'a str]) -> &'a str {
    match doc_eol {
        LineEnding::CrLf => "\r\n",
        LineEnding::Lf => "\n",
        LineEnding::Mixed => para
            .iter()
            .map(|l| terminator(l))
            .find(|t| !t.is_empty())
            .unwrap_or("\n"),
    }
}

fn advance_col(col: usize, text: &str, tab_width: usize) -> usize {
    let tab_width = tab_width.max(1);
    let mut c = col;
    for ch in text.chars() {
        if ch == '\t' {
            c += tab_width - (c % tab_width);
        } else {
            c += 1;
        }
    }
    c
}

fn wrap_paragraph(
    para: &[&str],
    max_width: usize,
    tab_width: usize,
    break_str: &str,
    out: &mut String,
) {
    let first_indent = leading_ws(textlines::content(para[0]));
    let cont_indent = if para.len() >= 2 {
        leading_ws(textlines::content(para[1]))
    } else {
        first_indent
    };
    let cont_cols = advance_col(0, cont_indent, tab_width);

    out.push_str(first_indent);
    let mut col = advance_col(0, first_indent, tab_width);
    let mut line_has_word = false;

    for &line in para {
        let body = textlines::content(line).trim_matches([' ', '\t']);
        for word in body.split([' ', '\t']).filter(|w| !w.is_empty()) {
            let word_cols = word.chars().count();
            if !line_has_word {
                out.push_str(word);
                col += word_cols;
                line_has_word = true;
            } else if col + 1 + word_cols <= max_width {
                out.push(' ');
                out.push_str(word);
                col += 1 + word_cols;
            } else {
                out.push_str(break_str);
                out.push_str(cont_indent);
                out.push_str(word);
                col = cont_cols + word_cols;
            }
        }
    }

    if let Some(last) = para.last() {
        out.push_str(terminator(last));
    }
}

fn unwrap_paragraph(para: &[&str], out: &mut String) {
    if para.len() == 1 {
        out.push_str(para[0]);
        return;
    }
    let first_content = textlines::content(para[0]);
    let first_indent = leading_ws(first_content);
    out.push_str(first_indent);
    out.push_str(first_content[first_indent.len()..].trim_end_matches([' ', '\t']));

    for &line in &para[1..] {
        let body = textlines::content(line).trim_matches([' ', '\t']);
        if !body.is_empty() {
            out.push(' ');
            out.push_str(body);
        }
    }

    if let Some(last) = para.last() {
        out.push_str(terminator(last));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_basic_paragraph_and_preserves_trailing_newline() {
        let input = "The quick brown fox jumps over the lazy dog.\n";
        let res = wrap_lines(input, None, 20, 2).unwrap();
        assert_eq!(res.start_char, 0);
        assert_eq!(res.end_char, input.chars().count());
        assert_eq!(
            res.replacement,
            "The quick brown fox\njumps over the lazy\ndog.\n"
        );
    }

    #[test]
    fn wrap_without_trailing_newline() {
        let input = "one two three four five";
        let res = wrap_lines(input, None, 10, 2).unwrap();
        assert_eq!(res.replacement, "one two\nthree four\nfive");
    }

    #[test]
    fn wrap_preserves_blank_lines_between_paragraphs() {
        let input = "alpha beta gamma delta\n\n   \nepsilon zeta eta theta\n";
        let res = wrap_lines(input, None, 12, 2).unwrap();
        assert_eq!(
            res.replacement,
            "alpha beta\ngamma delta\n\n   \nepsilon zeta\neta theta\n"
        );
    }

    #[test]
    fn wrap_preserves_indentation_and_hanging_continuation() {
        let input = "  first line here\n    second line continues here and keeps going\n";
        let res = wrap_lines(input, None, 24, 2).unwrap();
        assert_eq!(
            res.replacement,
            "  first line here second\n    line continues here\n    and keeps going\n"
        );
    }

    #[test]
    fn wrap_preserves_literal_tabs_and_measures_with_tab_width() {
        let input = "\tone two three four\n";
        // With tab_width = 4, "\tone two" is 4 + 7 = 11 cols; "\tone two three" is 17 cols.
        let res = wrap_lines(input, None, 12, 4).unwrap();
        assert_eq!(res.replacement, "\tone two\n\tthree\n\tfour\n");
    }

    #[test]
    fn wrap_keeps_overlong_word_intact() {
        let input = "see https://example.com/very/long/path now\n";
        let res = wrap_lines(input, None, 15, 2).unwrap();
        assert_eq!(
            res.replacement,
            "see\nhttps://example.com/very/long/path\nnow\n"
        );
    }

    #[test]
    fn wrap_preserves_crlf_line_endings() {
        let input = "alpha beta gamma delta\r\n\r\nepsilon zeta\r\n";
        let res = wrap_lines(input, None, 12, 2).unwrap();
        assert_eq!(
            res.replacement,
            "alpha beta\r\ngamma delta\r\n\r\nepsilon zeta\r\n"
        );
    }

    #[test]
    fn wrap_scoped_to_line_range() {
        let input = "first line stays untouched even if long\nalpha beta gamma delta\nlast line untouched\n";
        let res = wrap_lines(input, Some(1..=1), 12, 2).unwrap();
        assert_eq!(
            res.start_char,
            "first line stays untouched even if long\n".len()
        );
        assert_eq!(
            res.end_char,
            "first line stays untouched even if long\nalpha beta gamma delta\n".len()
        );
        assert_eq!(res.replacement, "alpha beta\ngamma delta\n");
    }

    #[test]
    fn wrap_returns_none_when_unchanged_or_empty_or_zero_width() {
        assert_eq!(wrap_lines("", None, 80, 2), None);
        assert_eq!(wrap_lines("short line\n", None, 80, 2), None);
        assert_eq!(wrap_lines("short line\n", None, 0, 2), None);
    }

    #[test]
    fn unwrap_joins_paragraphs_and_preserves_blank_lines_and_indent() {
        let input = "  alpha beta\n  gamma delta\n\n  epsilon\n  zeta\n";
        let res = unwrap_lines(input, None).unwrap();
        assert_eq!(
            res.replacement,
            "  alpha beta gamma delta\n\n  epsilon zeta\n"
        );
    }

    #[test]
    fn unwrap_preserves_internal_spaces_and_single_line_paragraphs() {
        let input = "already  spaced\n\nline  one\n  line  two\n";
        let res = unwrap_lines(input, None).unwrap();
        assert_eq!(res.replacement, "already  spaced\n\nline  one line  two\n");
    }

    #[test]
    fn unwrap_returns_none_when_nothing_to_join() {
        assert_eq!(unwrap_lines("", None), None);
        assert_eq!(unwrap_lines("single line\n\nanother\n", None), None);
    }

    #[test]
    fn unwrap_scoped_to_line_range() {
        let input = "keep\nthis\n\njoin\nthese\n";
        let res = unwrap_lines(input, Some(3..=4)).unwrap();
        assert_eq!(res.start_char, "keep\nthis\n\n".len());
        assert_eq!(res.end_char, input.len());
        assert_eq!(res.replacement, "join these\n");
    }

    #[test]
    fn wrap_counts_unicode_characters_not_bytes() {
        // Each 'é' is 2 bytes but 1 character: "éééé éééé" is 9 chars, 17 bytes.
        let input = "éééé éééé\n";
        assert_eq!(wrap_lines(input, None, 9, 2), None);
        let res = wrap_lines(input, None, 8, 2).unwrap();
        assert_eq!(res.replacement, "éééé\néééé\n");
    }
}
