//! Selecting a single word for context-menu spelling suggestions.
//!
//! Context-menu spelling is entirely on demand: the editor passes the current
//! selection here, the UI asks the dictionary for suggestions, and applying one
//! replaces only the trimmed word. Surrounding whitespace is never part of the
//! replacement range.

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
}
