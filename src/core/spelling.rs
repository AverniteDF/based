//! Selecting a single word for context-menu spelling suggestions.
//!
//! Context-menu spelling is entirely on demand: the editor passes the current
//! selection here, the UI asks the dictionary for suggestions, and applying one
//! replaces only the trimmed word. Surrounding whitespace is never part of the
//! replacement range.

use std::path::{Path, PathBuf};

/// Longest selected word offered to the spell checker. A selection can be
/// arbitrarily large (up to the 16 MiB document cap), but a dictionary lookup
/// and suggestion search only make sense for a single word.
pub const MAX_WORD_CHARS: usize = 128;

/// Suggestions listed under the **Spelling** submenu.
pub const MAX_SUGGESTIONS: usize = 10;

/// A single word inside a selection, with character offsets into the buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordSelection {
    /// Character offset of the first word character.
    pub start: usize,
    /// Character offset one past the last word character.
    pub end: usize,
    /// The trimmed word text between `start` and `end`.
    pub word: String,
}

/// Trim surrounding whitespace from a selection and return the remaining
/// single word, or `None` when the selection is not eligible for spelling
/// suggestions.
///
/// Offsets are character offsets into `text`, matching GtkTextIter offsets.
/// Surrounding whitespace is recorded only by the trimmed range: callers that
/// replace the word leave that whitespace in place.
pub fn word_in_selection(text: &str, start: usize, end: usize) -> Option<WordSelection> {
    let (start, end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let start_byte = byte_offset(text, start)?;
    let end_byte = byte_offset(text, end)?;
    let selected = &text[start_byte..end_byte];
    let trimmed = selected.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().any(char::is_whitespace)
        || trimmed.chars().any(char::is_control)
        || !trimmed.chars().any(|ch| ch.is_alphabetic())
    {
        return None;
    }
    let trimmed_start_bytes = trimmed
        .char_indices()
        .find(|(_, ch)| ch.is_alphanumeric())
        .map(|(idx, _)| idx)?;
    let trimmed_end_bytes = trimmed
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_alphanumeric())
        .map(|(idx, ch)| idx + ch.len_utf8())?;
    let core = &trimmed[trimmed_start_bytes..trimmed_end_bytes];
    if !core.chars().any(|ch| ch.is_alphabetic()) || core.chars().count() > MAX_WORD_CHARS {
        return None;
    }
    let ws_leading_chars = selected[..selected.len() - selected.trim_start().len()]
        .chars()
        .count();
    let punct_leading_chars = trimmed[..trimmed_start_bytes].chars().count();
    let leading_chars = ws_leading_chars + punct_leading_chars;
    let word_chars = core.chars().count();
    Some(WordSelection {
        start: start + leading_chars,
        end: start + leading_chars + word_chars,
        word: core.to_owned(),
    })
}

/// Keep non-empty, deduplicated dictionary suggestions different from the
/// selected word, capped at [`MAX_SUGGESTIONS`]. Suggestions may contain
/// spaces (for example "a lot" for "alot"); they become the replacement text
/// verbatim, so reject control characters that could alter line structure.
pub fn normalize_suggestions(
    word: &str,
    suggestions: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let mut out = Vec::new();
    for suggestion in suggestions {
        let suggestion = suggestion.trim();
        if suggestion.is_empty()
            || suggestion == word
            || suggestion.chars().any(char::is_control)
            || out.iter().any(|existing| existing == suggestion)
        {
            continue;
        }
        out.push(suggestion.to_owned());
        if out.len() == MAX_SUGGESTIONS {
            break;
        }
    }
    out
}

/// Byte offset of a character offset, requiring it to lie on a character
/// boundary and be at most the text's length.
fn byte_offset(text: &str, char_offset: usize) -> Option<usize> {
    if char_offset == 0 {
        return Some(0);
    }
    let mut chars = 0;
    for (byte, _) in text.char_indices() {
        if chars == char_offset {
            return Some(byte);
        }
        chars += 1;
    }
    (chars == char_offset).then_some(text.len())
}

/// Return Enchant-2's personal dictionary path for `language`
/// (`$XDG_CONFIG_HOME/enchant/<lang>.dic`, falling back to
/// `~/.config/enchant/<lang>.dic`).
///
/// Returns `None` if `language` is empty, `.`, `..`, or contains path
/// separators or NUL bytes, or if neither `XDG_CONFIG_HOME` (absolute) nor
/// `HOME` is set.
pub fn personal_dictionary_path(language: &str) -> Option<PathBuf> {
    let xdg_config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    personal_dictionary_path_in(language, xdg_config_home.as_deref(), home.as_deref())
}

/// Resolve Enchant-2's personal dictionary path from explicit environment
/// directory values.
pub fn personal_dictionary_path_in(
    language: &str,
    xdg_config_home: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if language.is_empty()
        || language.contains('/')
        || language.contains('\\')
        || language.contains('\0')
        || language == "."
        || language == ".."
    {
        return None;
    }
    let config_dir = match xdg_config_home {
        Some(dir) if dir.is_absolute() => dir.to_path_buf(),
        _ => home?.join(".config"),
    };
    Some(config_dir.join("enchant").join(format!("{language}.dic")))
}

/// Find the next or previous word in `text` for which `is_correct` returns
/// `false`, wrapping around once.
///
/// Forward searches start at or after the end of `(selection_start,
/// selection_end)`; backward searches end at or before its start. Both
/// offsets are character offsets matching `GtkTextIter`.
#[cfg(test)]
pub fn find_misspelled_word(
    text: &str,
    selection_start: usize,
    selection_end: usize,
    forward: bool,
    mut is_correct: impl FnMut(&str) -> bool,
) -> Option<WordSelection> {
    let (sel_start, sel_end) = if selection_start <= selection_end {
        (selection_start, selection_end)
    } else {
        (selection_end, selection_start)
    };
    if forward {
        find_misspelled_forward(text, sel_end, None, &mut is_correct)
            .or_else(|| find_misspelled_forward(text, 0, Some(sel_end), &mut is_correct))
    } else {
        find_misspelled_backward(text, Some(sel_start), None, &mut is_correct)
            .or_else(|| find_misspelled_backward(text, None, Some(sel_start), &mut is_correct))
    }
}

/// Find the first word in `text` with `min_start <= start` (and
/// `start < max_start` when `max_start` is `Some`) for which `is_correct`
/// returns `false`. Scans lazily with zero per-word heap allocations.
pub fn find_misspelled_forward(
    text: &str,
    min_start: usize,
    max_start: Option<usize>,
    mut is_correct: impl FnMut(&str) -> bool,
) -> Option<WordSelection> {
    let mut found = None;
    for_each_segment_forward(text, |segment, seg_start_char| {
        if let Some(limit) = max_start
            && seg_start_char >= limit
        {
            return false;
        }
        if is_skipped_segment(segment) {
            return true;
        }
        for_each_segment_word(segment, seg_start_char, |start, end, word| {
            if let Some(limit) = max_start
                && start >= limit
            {
                return false;
            }
            if start < min_start {
                return true;
            }
            if !is_correct(word) {
                found = Some(WordSelection {
                    start,
                    end,
                    word: word.to_owned(),
                });
                return false;
            }
            true
        })
    });
    found
}

/// Find the last word in `text` with `end <= max_end` (when `max_end` is
/// `Some`) and `end > min_end` (when `min_end` is `Some`) for which
/// `is_correct` returns `false`. Scans lazily from the end of `text` with no
/// full-document allocation.
pub fn find_misspelled_backward(
    text: &str,
    max_end: Option<usize>,
    min_end: Option<usize>,
    mut is_correct: impl FnMut(&str) -> bool,
) -> Option<WordSelection> {
    let total_chars = text.chars().count();
    let mut end_byte = text.len();
    let mut end_char = total_chars;
    let mut seg_words: Vec<(usize, usize, &str)> = Vec::new();

    while end_byte > 0 {
        // Skip trailing delimiters.
        while let Some(ch) = text[..end_byte].chars().next_back() {
            if !is_segment_delimiter(ch) {
                break;
            }
            end_byte -= ch.len_utf8();
            end_char -= 1;
        }
        if end_byte == 0 {
            break;
        }
        // Walk back to the start of this segment.
        let mut start_byte = end_byte;
        let mut start_char = end_char;
        while let Some(ch) = text[..start_byte].chars().next_back() {
            if is_segment_delimiter(ch) {
                break;
            }
            start_byte -= ch.len_utf8();
            start_char -= 1;
        }
        let segment = &text[start_byte..end_byte];
        let seg_end_char = end_char;
        end_byte = start_byte;
        end_char = start_char;

        if let Some(min) = min_end
            && seg_end_char <= min
        {
            break;
        }
        if is_skipped_segment(segment) {
            continue;
        }

        seg_words.clear();
        for_each_segment_word(segment, start_char, |start, end, word| {
            seg_words.push((start, end, word));
            true
        });
        for &(start, end, word) in seg_words.iter().rev() {
            if let Some(min) = min_end
                && end <= min
            {
                return None;
            }
            if let Some(max) = max_end
                && end > max
            {
                continue;
            }
            if !is_correct(word) {
                return Some(WordSelection {
                    start,
                    end,
                    word: word.to_owned(),
                });
            }
        }
    }
    None
}

/// Extract spell-checkable word candidates with character offsets into `text`.
///
/// URLs, filesystem paths, email addresses, tokens containing digits or
/// underscores (such as `snake_case` or `v2`), mixed-case identifiers (such as
/// `camelCase` or `GtkSourceView`), and words longer than [`MAX_WORD_CHARS`]
/// are skipped.
#[cfg(test)]
pub fn word_candidates(text: &str) -> Vec<WordSelection> {
    let mut out = Vec::new();
    for_each_segment_forward(text, |segment, seg_start_char| {
        if !is_skipped_segment(segment) {
            for_each_segment_word(segment, seg_start_char, |start, end, word| {
                out.push(WordSelection {
                    start,
                    end,
                    word: word.to_owned(),
                });
                true
            });
        }
        true
    });
    out
}

/// Visit each delimiter-separated segment in `text` from left to right along
/// with its starting character offset. Stops early when `visit` returns `false`.
fn for_each_segment_forward<'a>(text: &'a str, mut visit: impl FnMut(&'a str, usize) -> bool) {
    let mut chars = text.char_indices().enumerate().peekable();
    while let Some(&(start_char, (start_byte, ch))) = chars.peek() {
        if is_segment_delimiter(ch) {
            chars.next();
            continue;
        }
        let mut end_byte = start_byte;
        while let Some(&(_, (byte, c))) = chars.peek() {
            if is_segment_delimiter(c) {
                break;
            }
            end_byte = byte + c.len_utf8();
            chars.next();
        }
        if !visit(&text[start_byte..end_byte], start_char) {
            break;
        }
    }
}

fn is_segment_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '(' | ')' | '[' | ']' | '<' | '>' | '{' | '}' | '"')
}

fn is_skipped_segment(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    bytes.contains(&b'/')
        || bytes.contains(&b'\\')
        || bytes.contains(&b'@')
        || segment.contains("://")
        || starts_with_ascii_ignore_case(bytes, b"www.")
        || starts_with_ascii_ignore_case(bytes, b"mailto:")
}

fn starts_with_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .get(..needle.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(needle))
}

fn is_word_body_char(ch: char) -> bool {
    ch.is_alphabetic() || ch.is_ascii_digit() || matches!(ch, '_' | '\'' | '’')
}

fn is_apostrophe(ch: char) -> bool {
    matches!(ch, '\'' | '’')
}

/// Visit each checkable word inside `segment` from left to right. Returns
/// `false` if `visit` requested early termination.
fn for_each_segment_word<'a>(
    segment: &'a str,
    segment_start_char: usize,
    mut visit: impl FnMut(usize, usize, &'a str) -> bool,
) -> bool {
    let mut chars = segment.char_indices().enumerate().peekable();
    while let Some(&(rel_start, (start_byte, ch))) = chars.peek() {
        if !is_word_body_char(ch) {
            chars.next();
            continue;
        }
        let mut end_byte = start_byte;
        while let Some(&(_, (byte, c))) = chars.peek() {
            if !is_word_body_char(c) {
                break;
            }
            end_byte = byte + c.len_utf8();
            chars.next();
        }
        let raw = &segment[start_byte..end_byte];
        let leading_trimmed = raw.trim_start_matches(is_apostrophe);
        let leading_bytes = raw.len() - leading_trimmed.len();
        let trimmed = leading_trimmed.trim_end_matches(is_apostrophe);
        if trimmed.is_empty() || !is_checkable_word(trimmed) {
            continue;
        }
        let start = segment_start_char + rel_start + raw[..leading_bytes].chars().count();
        let word_chars = trimmed.chars().count();
        if !visit(start, start + word_chars, trimmed) {
            return false;
        }
    }
    true
}

fn is_checkable_word(word: &str) -> bool {
    let mut has_alpha = false;
    let mut prev_lower = false;
    let mut count = 0usize;
    for ch in word.chars() {
        count += 1;
        if count > MAX_WORD_CHARS {
            return false;
        }
        if ch.is_ascii_digit() || ch == '_' {
            return false;
        }
        if ch.is_alphabetic() {
            has_alpha = true;
            if prev_lower && ch.is_uppercase() {
                return false;
            }
            prev_lower = ch.is_lowercase();
        } else {
            prev_lower = false;
        }
    }
    has_alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_surrounding_whitespace_and_preserves_word_range() {
        let text = "  teh\tword ";
        let selection = word_in_selection(text, 0, 6).unwrap();
        assert_eq!(selection.word, "teh");
        assert_eq!((selection.start, selection.end), (2, 5));
        // Replacing only the word range keeps the leading and trailing
        // whitespace byte-for-byte intact.
        let start = text.char_indices().nth(selection.start).unwrap().0;
        let end = if selection.end == text.chars().count() {
            text.len()
        } else {
            text.char_indices().nth(selection.end).unwrap().0
        };
        assert_eq!(
            format!("{}{}{}", &text[..start], "the", &text[end..]),
            "  the\tword "
        );
    }

    #[test]
    fn trims_unicode_characters_using_character_offsets() {
        let text = "é  wörd  ü";
        let (start, end) = (3, 9);
        let selection = word_in_selection(text, start, end).unwrap();
        assert_eq!(selection.word, "wörd");
        assert_eq!((selection.start, selection.end), (3, 7));
    }

    #[test]
    fn rejects_non_single_words_and_unbounded_selections() {
        let text = "two words";
        assert_eq!(word_in_selection(text, 0, 9), None);
        assert_eq!(
            word_in_selection(text, 0, 3),
            Some(WordSelection {
                start: 0,
                end: 3,
                word: "two".to_string(),
            })
        );
        assert_eq!(word_in_selection("   \t\n", 0, 5), None);
        assert_eq!(word_in_selection("", 0, 0), None);
        assert_eq!(word_in_selection("...", 0, 3), None);
        assert_eq!(word_in_selection("word\rnext", 0, 9), None);
        let long = "a".repeat(MAX_WORD_CHARS + 1);
        assert_eq!(word_in_selection(&long, 0, long.chars().count()), None);
        let max = "a".repeat(MAX_WORD_CHARS);
        assert!(word_in_selection(&max, 0, max.chars().count()).is_some());
        // Reversed offsets are normalized; offsets past the end are rejected.
        assert_eq!(word_in_selection("word", 3, 0).unwrap().word, "wor");
        assert_eq!(word_in_selection("word", 0, 99), None);
    }

    #[test]
    fn normalizes_and_caps_suggestions() {
        let suggestions = normalize_suggestions(
            "teh",
            [
                "the".to_string(),
                "the".to_string(),
                "ten".to_string(),
                "teh".to_string(),
                "".to_string(),
                "a lot".to_string(),
                "bad\nword".to_string(),
            ],
        );
        assert_eq!(suggestions, ["the", "ten", "a lot"]);

        let many = (0..20).map(|index| format!("word{index}"));
        assert_eq!(normalize_suggestions("typo", many).len(), MAX_SUGGESTIONS);
    }

    #[test]
    fn word_candidates_skips_urls_paths_emails_and_identifiers() {
        let text = "Visit [teh](https://example.com/bad_url) or /usr/local/bin/fooo \
                    or C:\\temp\\baad or mail@exmple.org, snake_case, camelCase, \
                    GtkSourceView, sha256, v2, don't, 'quoted', well-knwn.";
        let got: Vec<String> = word_candidates(text)
            .into_iter()
            .map(|candidate| candidate.word)
            .collect();
        let expected = [
            "Visit", "teh", "or", "or", "or", "don't", "quoted", "well", "knwn",
        ];
        assert_eq!(got, expected);
    }

    #[test]
    fn word_candidates_preserves_unicode_char_offsets() {
        let text = "é  wörd  ü";
        let words = word_candidates(text);
        assert_eq!(words.len(), 3);
        assert_eq!(words[1].word, "wörd");
        assert_eq!((words[1].start, words[1].end), (3, 7));
    }

    #[test]
    fn find_misspelled_word_moves_forward_backward_and_wraps() {
        let text = "ok teh good recieve fine";
        let is_correct = |word: &str| !matches!(word, "teh" | "recieve");

        let first = find_misspelled_word(text, 0, 0, true, is_correct).unwrap();
        assert_eq!(first.word, "teh");
        assert_eq!((first.start, first.end), (3, 6));

        let second = find_misspelled_word(text, first.start, first.end, true, is_correct).unwrap();
        assert_eq!(second.word, "recieve");

        // Forward from second wraps to first.
        let wrapped =
            find_misspelled_word(text, second.start, second.end, true, is_correct).unwrap();
        assert_eq!(wrapped.word, "teh");

        // Backward from first wraps to second.
        let back_wrap =
            find_misspelled_word(text, first.start, first.end, false, is_correct).unwrap();
        assert_eq!(back_wrap.word, "recieve");

        // Backward from second finds first.
        let prev = find_misspelled_word(text, second.start, second.end, false, is_correct).unwrap();
        assert_eq!(prev.word, "teh");

        // Reversed selection offsets are normalized.
        let norm = find_misspelled_word(text, first.end, first.start, true, is_correct).unwrap();
        assert_eq!(norm.word, "recieve");

        // All words correct -> None.
        assert_eq!(find_misspelled_word(text, 0, 0, true, |_| true), None);
    }

    #[test]
    fn find_misspelled_word_respects_max_word_chars() {
        let long = "a".repeat(MAX_WORD_CHARS + 1);
        let text = format!("{long} teh");
        let found = find_misspelled_word(&text, 0, 0, true, |_| false).unwrap();
        assert_eq!(found.word, "teh");
    }

    #[test]
    fn personal_dictionary_path_resolves_and_validates() {
        assert_eq!(
            personal_dictionary_path_in(
                "en_US",
                Some(Path::new("/xdg/config")),
                Some(Path::new("/home/user")),
            ),
            Some(PathBuf::from("/xdg/config/enchant/en_US.dic"))
        );
        assert_eq!(
            personal_dictionary_path_in("en_US", None, Some(Path::new("/home/user"))),
            Some(PathBuf::from("/home/user/.config/enchant/en_US.dic"))
        );
        assert_eq!(
            personal_dictionary_path_in(
                "en_US",
                Some(Path::new("relative/config")),
                Some(Path::new("/home/user")),
            ),
            Some(PathBuf::from("/home/user/.config/enchant/en_US.dic"))
        );
        assert_eq!(personal_dictionary_path_in("en_US", None, None), None);
        for bad in ["", ".", "..", "../en_US", "a/b", "a\\b", "a\0b"] {
            assert_eq!(
                personal_dictionary_path_in(bad, Some(Path::new("/cfg")), None),
                None,
                "expected {bad:?} to be rejected"
            );
        }
    }

    #[test]
    fn skipped_segment_matches_case_insensitively_without_allocation() {
        let text = "WWW.exmple.com MAILTO:bad HTTP://exmple.org/foo valid teh";
        let got: Vec<String> = word_candidates(text)
            .into_iter()
            .map(|candidate| candidate.word)
            .collect();
        assert_eq!(got, ["valid", "teh"]);
    }

    #[test]
    fn find_misspelled_stops_at_first_match_in_both_directions() {
        let text = "first teh middle ok recieve last";
        let mut checked = Vec::new();
        let fwd = find_misspelled_forward(text, 0, None, |word| {
            checked.push(word.to_owned());
            word != "teh"
        })
        .unwrap();
        assert_eq!(fwd.word, "teh");
        assert_eq!(checked, ["first", "teh"]);

        checked.clear();
        let back = find_misspelled_backward(text, None, None, |word| {
            checked.push(word.to_owned());
            word != "recieve"
        })
        .unwrap();
        assert_eq!(back.word, "recieve");
        assert_eq!(checked, ["last", "recieve"]);
    }

    #[test]
    fn word_in_selection_trims_surrounding_punctuation_and_preserves_internal() {
        let text = " (teh), don't ";
        let comma = word_in_selection(text, 1, 7).unwrap();
        assert_eq!(comma.word, "teh");
        assert_eq!(comma.start, 2);
        assert_eq!(comma.end, 5);

        let apostrophe = word_in_selection(text, 8, 13).unwrap();
        assert_eq!(apostrophe.word, "don't");
        assert_eq!(apostrophe.start, 8);
        assert_eq!(apostrophe.end, 13);

        assert!(word_in_selection("...,", 0, 4).is_none());
    }
}
