//! User preferences for editing, session restoration and scratchpad autosave.

use std::io;
use std::path::Path;
use std::time::Duration;

use super::fsutil;
use super::indent::IndentStyle;

pub const DEFAULT_TAB_WIDTH: u32 = 2;
pub const MAX_TAB_WIDTH: u32 = 32;
pub const MAX_SPACES_PER_INDENT: u32 = 32;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScratchpadAutosave {
    OneSecond,
    #[default]
    FiveSeconds,
    SixtySeconds,
    OnClose,
}

impl ScratchpadAutosave {
    pub const OPTIONS: [Self; 4] = [
        Self::OneSecond,
        Self::FiveSeconds,
        Self::SixtySeconds,
        Self::OnClose,
    ];

    pub fn delay(self) -> Option<Duration> {
        let seconds = match self {
            Self::OneSecond => 1,
            Self::FiveSeconds => 5,
            Self::SixtySeconds => 60,
            Self::OnClose => return None,
        };
        Some(Duration::from_secs(seconds))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behavior {
    pub remember_session: bool,
    pub remember_recent: bool,
    pub sort_tabs_alphabetically: bool,
    pub auto_indentation: bool,
    pub indentation_character: IndentStyle,
    pub spaces_per_indent: u32,
    pub tab_width: u32,
    pub scratchpad_autosave: ScratchpadAutosave,
    /// Enchant/libspelling language code for context-menu spelling
    /// suggestions; `None` is **Off**.
    pub spell_check_language: Option<String>,
}

impl Default for Behavior {
    fn default() -> Self {
        Self {
            remember_session: true,
            remember_recent: true,
            sort_tabs_alphabetically: false,
            auto_indentation: true,
            indentation_character: IndentStyle::Spaces,
            spaces_per_indent: 2,
            tab_width: DEFAULT_TAB_WIDTH,
            scratchpad_autosave: ScratchpadAutosave::default(),
            spell_check_language: None,
        }
    }
}

impl Behavior {
    pub fn load(path: &Path) -> Self {
        let mut settings = Self::default();
        let Ok(text) = fsutil::read_utf8_limited(path, 4096) else {
            return settings;
        };
        for line in text.lines() {
            match line.split_once('=') {
                Some(("remember-session", value)) => {
                    if let Ok(value) = value.parse() {
                        settings.remember_session = value;
                    }
                }
                Some(("remember-recent", value)) => {
                    if let Ok(value) = value.parse() {
                        settings.remember_recent = value;
                    }
                }
                Some(("sort-tabs-alphabetically", value)) => {
                    if let Ok(value) = value.parse() {
                        settings.sort_tabs_alphabetically = value;
                    }
                }
                Some(("auto-indentation", value)) => {
                    if let Ok(value) = value.parse() {
                        settings.auto_indentation = value;
                    }
                }
                Some(("tab-width", value)) => {
                    if let Ok(value) = value.parse()
                        && (1..=MAX_TAB_WIDTH).contains(&value)
                    {
                        settings.tab_width = value;
                    }
                }
                Some(("indentation-character", value)) => {
                    if let Some(style) = IndentStyle::from_setting(value) {
                        settings.indentation_character = style;
                    }
                }
                Some(("spaces-per-indent", value)) => {
                    if let Ok(value) = value.parse()
                        && (1..=MAX_SPACES_PER_INDENT).contains(&value)
                    {
                        settings.spaces_per_indent = value;
                    }
                }
                Some(("scratchpad-autosave", value)) => {
                    if let Ok(seconds) = value.parse::<u64>()
                        && let Some(option) =
                            ScratchpadAutosave::OPTIONS.into_iter().find(|option| {
                                option.delay().map_or(0, |delay| delay.as_secs()) == seconds
                            })
                    {
                        settings.scratchpad_autosave = option;
                    }
                }
                Some(("spell-check-language", value)) => {
                    if value.is_empty() {
                        settings.spell_check_language = None;
                    } else if value.chars().count() <= 64 && !value.chars().any(char::is_control) {
                        settings.spell_check_language = Some(value.to_owned());
                    }
                }
                _ => {}
            }
        }
        settings
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let text = format!(
            "remember-session={}\nremember-recent={}\nsort-tabs-alphabetically={}\nauto-indentation={}\ntab-width={}\nindentation-character={}\nspaces-per-indent={}\nscratchpad-autosave={}\nspell-check-language={}\n",
            self.remember_session,
            self.remember_recent,
            self.sort_tabs_alphabetically,
            self.auto_indentation,
            self.tab_width,
            self.indentation_character.setting(),
            self.spaces_per_indent,
            self.scratchpad_autosave
                .delay()
                .map_or(0, |delay| delay.as_secs()),
            self.spell_check_language.as_deref().unwrap_or(""),
        );
        fsutil::atomic_write_if_changed(path, &text, true).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behavior_defaults_and_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "based-behavior-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("behavior");

        assert_eq!(Behavior::load(&path), Behavior::default());
        assert!(Behavior::default().remember_session);
        assert!(!Behavior::default().sort_tabs_alphabetically);
        assert_eq!(Behavior::default().spell_check_language, None);

        let custom = Behavior {
            remember_session: false,
            remember_recent: false,
            sort_tabs_alphabetically: true,
            auto_indentation: false,
            indentation_character: IndentStyle::Tabs,
            spaces_per_indent: 4,
            tab_width: 8,
            scratchpad_autosave: ScratchpadAutosave::OnClose,
            spell_check_language: Some("en_US".to_string()),
        };
        custom.save(&path).unwrap();
        assert_eq!(Behavior::load(&path), custom);

        let disabled = Behavior {
            spell_check_language: None,
            ..custom
        };
        disabled.save(&path).unwrap();
        assert_eq!(Behavior::load(&path), disabled);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
