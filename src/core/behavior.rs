//! User preferences for session restoration and scratchpad autosave.

use std::io;
use std::path::Path;
use std::time::Duration;

use super::fsutil;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScratchpadAutosave {
    #[default]
    OneSecond,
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Behavior {
    pub remember_tabs: bool,
    pub remember_sidebar: bool,
    pub scratchpad_autosave: ScratchpadAutosave,
}

impl Behavior {
    pub fn load(path: &Path) -> Self {
        let mut settings = Self::default();
        let Ok(text) = fsutil::read_utf8_limited(path, 4096) else {
            return settings;
        };
        for line in text.lines() {
            match line.split_once('=') {
                Some(("remember-tabs", value)) => {
                    if let Ok(value) = value.parse() {
                        settings.remember_tabs = value;
                    }
                }
                Some(("remember-sidebar", value)) => {
                    if let Ok(value) = value.parse() {
                        settings.remember_sidebar = value;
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
                _ => {}
            }
        }
        settings
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        let text = format!(
            "remember-tabs={}\nremember-sidebar={}\nscratchpad-autosave={}\n",
            self.remember_tabs,
            self.remember_sidebar,
            self.scratchpad_autosave
                .delay()
                .map_or(0, |delay| delay.as_secs()),
        );
        fsutil::atomic_write_if_changed(path, &text, true).map(|_| ())
    }
}
