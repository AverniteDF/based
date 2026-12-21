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
        || trimmed.chars().count() > MAX_WORD_CHARS
    {
        return None;
    }
    let leading_chars = selected[..selected.len() - selected.trim_start().len()]
        .chars()
        .count();
    let word_chars = trimmed.chars().count();
    Some(WordSelection {
        start: start + leading_chars,
        end: start + leading_chars + word_chars,
        word: trimmed.to_owned(),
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
    let words = word_candidates(text);
    if forward {
        let split = words.partition_point(|candidate| candidate.start < sel_end);
        words[split..]
            .iter()
            .chain(words[..split].iter())
            .find(|candidate| !is_correct(&candidate.word))
            .cloned()
    } else {
        let split = words.partition_point(|candidate| candidate.end <= sel_start);
        words[..split]
            .iter()
            .rev()
            .chain(words[split..].iter().rev())
            .find(|candidate| !is_correct(&candidate.word))
            .cloned()
    }
}

/// Extract spell-checkable word candidates with character offsets into `text`.
///
/// URLs, filesystem paths, email addresses, tokens containing digits or
/// underscores (such as `snake_case` or `v2`), mixed-case identifiers (such as
/// `camelCase` or `GtkSourceView`), and words longer than [`MAX_WORD_CHARS`]
/// are skipped.
pub fn word_candidates(text: &str) -> Vec<WordSelection> {
    let mut out = Vec::new();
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
        let segment = &text[start_byte..end_byte];
        if is_skipped_segment(segment) {
            continue;
        }
        push_segment_words(segment, start_char, &mut out);
    }

    out
}

fn is_segment_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '(' | ')' | '[' | ']' | '<' | '>' | '{' | '}' | '"')
}

fn is_skipped_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    lower.contains("://")
        || lower.starts_with("www.")
        || lower.starts_with("mailto:")
        || segment.contains('/')
        || segment.contains('\\')
        || segment.contains('@')
}

fn is_word_body_char(ch: char) -> bool {
    ch.is_alphabetic() || ch.is_ascii_digit() || matches!(ch, '_' | '\'' | '’')
}

fn is_apostrophe(ch: char) -> bool {
    matches!(ch, '\'' | '’')
}

fn push_segment_words(segment: &str, segment_start_char: usize, out: &mut Vec<WordSelection>) {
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
        if trimmed.is_empty() {
            continue;
        }
        if !is_checkable_word(trimmed) {
            continue;
        }
        let start = segment_start_char + rel_start + raw[..leading_bytes].chars().count();
        let word_chars = trimmed.chars().count();
        out.push(WordSelection {
            start,
            end: start + word_chars,
            word: trimmed.to_owned(),
        });
    }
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
}
