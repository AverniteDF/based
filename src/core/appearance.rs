//! Toolkit-free, app-written content font and editor appearance preferences.

use std::io;
use std::path::{Path, PathBuf};

use super::fsutil::{atomic_write, data_home, read_utf8_limited};

/// State files are small; anything larger is ignored at startup.
const MAX_STATE_BYTES: u64 = 64 * 1024;

pub const DEFAULT_FONT_FAMILY: &str = "JetBrains Mono, Monospace";
pub const DEFAULT_FONT_SIZE_PT: u32 = 12;
pub const MIN_FONT_SIZE_PT: u32 = 6;
pub const MAX_FONT_SIZE_PT: u32 = 48;
pub const DEFAULT_HIGHLIGHT_CURRENT_LINE: bool = false;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Appearance {
    font_family: String,
    font_size_pt: u32,
    highlight_current_line: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_FONT_FAMILY.into(),
            font_size_pt: DEFAULT_FONT_SIZE_PT,
            highlight_current_line: DEFAULT_HIGHLIGHT_CURRENT_LINE,
        }
    }
}

impl Appearance {
    /// A comma-separated list of unquoted family names, safe for CSS and state files.
    #[cfg(test)]
    pub fn new(font_family: &str, font_size_pt: u32) -> Result<Self, &'static str> {
        Self::default().with_font(font_family, font_size_pt)
    }

    /// Return a copy with validated font settings while preserving other fields.
    pub fn with_font(mut self, font_family: &str, font_size_pt: u32) -> Result<Self, &'static str> {
        let font_family = font_family.trim();
        if !valid_font_family(font_family) {
            return Err(
                "Use comma-separated font names containing letters, numbers, spaces, hyphens or underscores.",
            );
        }
        if !(MIN_FONT_SIZE_PT..=MAX_FONT_SIZE_PT).contains(&font_size_pt) {
            return Err("Font size must be a whole number from 6 to 48 pt.");
        }
        self.font_family = font_family.into();
        self.font_size_pt = font_size_pt;
        Ok(self)
    }

    pub fn with_highlight_current_line(mut self, highlight_current_line: bool) -> Self {
        self.highlight_current_line = highlight_current_line;
        self
    }

    pub fn font_family(&self) -> &str {
        &self.font_family
    }

    pub fn font_size_pt(&self) -> u32 {
        self.font_size_pt
    }

    pub fn highlight_current_line(&self) -> bool {
        self.highlight_current_line
    }

    pub fn default_path() -> PathBuf {
        data_home().join("based").join("appearance")
    }

    pub fn load_from(path: &Path) -> Self {
        read_utf8_limited(path, MAX_STATE_BYTES)
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Invalid lines do not erase a previous valid value of either field.
    pub fn parse(text: &str) -> Self {
        let mut value = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((key, raw)) = line.split_once('=') else {
                continue;
            };
            let raw = raw.trim();
            match key.trim() {
                "font_family" if valid_font_family(raw) => value.font_family = raw.into(),
                "font_size_pt" => {
                    if let Ok(size) = raw.parse::<u32>()
                        && (MIN_FONT_SIZE_PT..=MAX_FONT_SIZE_PT).contains(&size)
                    {
                        value.font_size_pt = size;
                    }
                }
                "highlight_current_line" => {
                    if let Ok(highlight) = raw.parse::<bool>() {
                        value.highlight_current_line = highlight;
                    }
                }
                _ => {}
            }
        }
        value
    }

    pub fn render(&self) -> String {
        format!(
            "# based appearance (written by based)\nfont_family = {}\nfont_size_pt = {}\nhighlight_current_line = {}\n",
            self.font_family, self.font_size_pt, self.highlight_current_line
        )
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        atomic_write(path, &self.render(), true)
    }
}

/// Move an installed family to the front of a comma-separated fallback list.
/// Existing spelling and spacing are kept when the family is already first.
pub fn prioritize_font_family(current: &str, family: &str) -> String {
    let family = family.trim();
    if family.is_empty() {
        return current.to_string();
    }
    let names: Vec<&str> = current
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect();
    let family_lower = family.to_lowercase();
    let same = |name: &str| name.to_lowercase() == family_lower;
    if names.first().is_some_and(|name| same(name)) {
        return current.to_string();
    }
    let mut prioritized = vec![family];
    prioritized.extend(names.into_iter().filter(|name| !same(name)));
    prioritized.join(", ")
}

pub(crate) fn valid_font_family(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | ','))
        && value.split(',').all(|name| {
            name.trim()
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn malformed_values_do_not_erase_valid_values() {
        let value = Appearance::parse(
            "font_family = Fira Code, monospace\nfont_size_pt = 18\nhighlight_current_line = true\nfont_family = a; color: red\nfont_size_pt = 999\nhighlight_current_line = maybe\nunknown = x\n",
        );
        assert_eq!(
            value,
            Appearance::new("Fira Code, monospace", 18)
                .unwrap()
                .with_highlight_current_line(true)
        );
        for bad in [
            "",
            "a,b,",
            "x; color:red",
            "'Hack'",
            "A/*x*/",
            "A\nB",
            "123",
            "A\\B",
        ] {
            assert!(Appearance::new(bad, 12).is_err(), "{bad:?}");
        }
        for bad in [0, 5, 49, u32::MAX] {
            assert!(Appearance::new("monospace", bad).is_err());
        }
        assert_eq!(
            Appearance::parse("font_size_pt = 12.5\n"),
            Appearance::default()
        );
        assert_eq!(
            Appearance::parse("# comment\ngarbage\n"),
            Appearance::default()
        );
    }

    #[test]
    fn prioritizing_a_family_keeps_fallbacks_without_duplicates() {
        assert_eq!(
            prioritize_font_family("JetBrains Mono, monospace", "Fira Code"),
            "Fira Code, JetBrains Mono, monospace"
        );
        assert_eq!(
            prioritize_font_family("Fira Code, JetBrains Mono, monospace", "JetBrains Mono"),
            "JetBrains Mono, Fira Code, monospace"
        );
        // Already first: preserve the draft exactly, including its spacing.
        assert_eq!(
            prioritize_font_family("Fira Code,  monospace", "Fira Code"),
            "Fira Code,  monospace"
        );
        assert_eq!(
            prioritize_font_family("Fira Code, fira code, monospace", "FIRA CODE"),
            "Fira Code, fira code, monospace"
        );
        assert_eq!(
            prioritize_font_family("monospace, FIRA CODE, serif", "Fira Code"),
            "Fira Code, monospace, serif"
        );
        assert_eq!(prioritize_font_family("", "Fira Code"), "Fira Code");
        assert_eq!(
            prioritize_font_family("Fira Code, monospace", "  "),
            "Fira Code, monospace"
        );
    }

    #[test]
    fn roundtrip_and_file_errors() {
        let dir = std::env::temp_dir().join(format!(
            "based-appearance-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("nested/appearance");
        assert_eq!(Appearance::load_from(&path), Appearance::default());
        let value = Appearance::new("Hack, monospace", 48)
            .unwrap()
            .with_highlight_current_line(true);
        assert_eq!(Appearance::parse(&value.render()), value);
        value.save_to(&path).unwrap();
        assert_eq!(Appearance::load_from(&path), value);
        assert!(value.save_to(&dir).is_err());
        // The file is otherwise valid; only the size cap must reject it.
        fs::write(
            &path,
            format!("{}#{}", value.render(), "x".repeat(70 * 1024)),
        )
        .unwrap();
        assert_eq!(Appearance::load_from(&path), Appearance::default());
        fs::remove_dir_all(dir).unwrap();
    }
}
