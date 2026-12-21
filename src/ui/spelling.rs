//! On-demand context-menu spelling suggestions backed by libspelling/Enchant.
//!
//! Only the checker and dictionary language list are used: no text-buffer
//! adapter, tags or background checking are installed. A checker is created
//! lazily for the language selected in **Manage App… → Behavior**, and a
//! suggestion lookup runs only when the editor context menu is opened on an
//! eligible selection.

use gtk::gio::prelude::ListModelExt;
use gtk::prelude::CastNone;
use libspelling::{Checker, Language, Provider};

use crate::core::spelling::{self, WordSelection};

/// Initialize libspelling once at application startup.
pub(crate) fn initialize() {
    libspelling::init();
}

/// One installed dictionary language offered in the Behavior tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpellLanguage {
    pub code: String,
    pub name: String,
}

/// Installed dictionary languages, sorted by display name. The provider uses
/// Enchant-2, so this reflects the system's hunspell/aspell dictionaries.
pub(crate) fn languages() -> Vec<SpellLanguage> {
    let provider = Provider::default();
    let model = provider.list_languages();
    let mut languages = Vec::new();
    for index in 0..model.n_items() {
        let Some(language) = model.item(index).and_downcast::<Language>() else {
            continue;
        };
        let Some(code) = language.code() else {
            continue;
        };
        if code.is_empty() {
            continue;
        }
        let code = code.to_string();
        if languages
            .iter()
            .any(|existing: &SpellLanguage| existing.code == code)
        {
            continue;
        }
        let name = language
            .name()
            .filter(|name| !name.is_empty())
            .map_or_else(|| code.clone(), |name| name.to_string());
        languages.push(SpellLanguage { code, name });
    }
    languages.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.code.cmp(&b.code))
    });
    languages
}

/// Lazily loaded dictionary checker shared by all editor tabs.
#[derive(Default)]
pub(crate) struct Speller {
    language: Option<String>,
    checker: Option<Checker>,
    unavailable: bool,
}

impl Speller {
    pub(crate) fn new(language: Option<String>) -> Self {
        Self {
            language,
            checker: None,
            unavailable: false,
        }
    }

    /// True when a language is selected. An unavailable dictionary still
    /// counts as selected but simply produces no suggestions.
    pub(crate) fn is_enabled(&self) -> bool {
        self.language.is_some()
    }

    pub(crate) fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    pub(crate) fn set_language(&mut self, language: Option<String>) {
        if self.language != language {
            self.language = language;
            self.checker = None;
            self.unavailable = false;
        }
    }

    /// Clear the cached Enchant checker so the next lookup reloads the
    /// personal dictionary from disk.
    pub(crate) fn reload(&mut self) {
        self.checker = None;
        self.unavailable = false;
    }

    fn ensure_checker(&mut self) -> Option<&Checker> {
        let language = self.language.as_deref()?;
        if self.checker.is_none() && !self.unavailable {
            let provider = Provider::default();
            if provider.supports_language(language) {
                self.checker = Some(Checker::new(Some(&provider), Some(language)));
            } else {
                self.unavailable = true;
            }
        }
        let checker = self.checker.as_ref()?;
        if checker.language().as_deref() != Some(language) {
            return None;
        }
        Some(checker)
    }

    /// True if `word` is recognized by the active dictionary, or when no
    /// checker is available. Loading the dictionary happens on the first
    /// request.
    pub(crate) fn check_word(&mut self, word: &str) -> bool {
        match self.ensure_checker() {
            Some(checker) => checker.check_word(word),
            None => true,
        }
    }

    /// Add `word` to the active dictionary's personal word list via Enchant.
    /// No-op when spelling is off or no dictionary is available.
    pub(crate) fn add_word(&mut self, word: &str) {
        if let Some(checker) = self.ensure_checker() {
            checker.add_word(word);
        }
    }

    /// Suggestions for `word` in the selected language, or an empty list when
    /// spelling is off, the word is spelled correctly, or no dictionary is
    /// available. Loading the dictionary happens on the first request.
    pub(crate) fn suggestions(&mut self, word: &str) -> Vec<String> {
        let Some(checker) = self.ensure_checker() else {
            return Vec::new();
        };
        if checker.check_word(word) {
            return Vec::new();
        }
        spelling::normalize_suggestions(
            word,
            checker
                .list_corrections(word)
                .into_iter()
                .map(|suggestion| suggestion.to_string()),
        )
    }
}

/// Whether the current editor state allows spelling suggestions for the
/// selection. Returns the trimmed single word with its buffer offsets.
pub(crate) fn selected_word(
    enabled: bool,
    editable: bool,
    text: &str,
    selection_start: usize,
    selection_end: usize,
) -> Option<WordSelection> {
    if !enabled || !editable {
        return None;
    }
    spelling::word_in_selection(text, selection_start, selection_end)
}
