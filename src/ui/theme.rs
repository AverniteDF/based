//! Apply the current theme to all live buffers, CSS, change listeners and
//! font-dependent appearance listeners.
//! Only the active theme is loaded at startup; the full catalog is discovered
//! and loaded lazily on first use, and user theme edits require restart once loaded.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use gtk::{gdk, glib};
use sourceview5::prelude::*;

use super::theme_catalog::LazyCatalog;
pub use super::theme_catalog::LoadedTheme;
use super::theme_palette::Palette;
use crate::core::appearance::Appearance;
use crate::core::fsutil::{ReadError, data_home, read_utf8_limited};
use crate::core::themes;

const STYLESHEET: &str = include_str!("../../assets/based.css");

/// The remembered-theme state file is tiny; larger files are ignored.
const MAX_STATE_BYTES: u64 = 64 * 1024;

pub const CONTENT_CLASS: &str = "based-content";
pub const PREVIEW_FONT_CLASS: &str = "based-preview-font";
pub const DIRTY_CLASS: &str = "based-dirty";

thread_local! {
    static CATALOG: RefCell<Option<LazyCatalog>> = const { RefCell::new(None) };
    static CURRENT: RefCell<Option<Rc<LoadedTheme>>> = const { RefCell::new(None) };
    static BUFFERS: RefCell<Vec<glib::WeakRef<sourceview5::Buffer>>> = const { RefCell::new(Vec::new()) };
    /// Returning false unregisters a listener.
    static LISTENERS: RefCell<Vec<Box<dyn Fn() -> bool>>> = const { RefCell::new(Vec::new()) };
    /// Appearance changes only. Kept separate from `LISTENERS` so a font change
    /// can re-measure font-dependent widgets without recolouring or repainting.
    static APPEARANCE_LISTENERS: RefCell<Vec<Box<dyn Fn() -> bool>>> =
        const { RefCell::new(Vec::new()) };
    static CSS: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    static APPEARANCE: RefCell<Appearance> = RefCell::new(Appearance::default());
}

pub fn current() -> Rc<LoadedTheme> {
    CURRENT.with_borrow(|current| {
        current
            .clone()
            .expect("theme::install before UI construction")
    })
}

/// Return the built-in Based Dark (`dark = true`) or Based Light (`dark = false`)
/// theme without forcing discovery of user theme bundles.
pub fn builtin(dark: bool) -> Rc<LoadedTheme> {
    CATALOG.with_borrow_mut(|catalog| {
        let catalog = catalog.as_mut().expect("theme catalog installed");
        let theme = catalog.ensure_builtin(dark);
        catalog.emit_new_diagnostics();
        theme
    })
}

pub fn catalog() -> Vec<Rc<LoadedTheme>> {
    CATALOG.with_borrow_mut(|catalog| {
        catalog
            .as_mut()
            .expect("theme catalog installed")
            .ensure_full()
            .entries
            .clone()
    })
}

#[cfg(test)]
pub fn by_id(id: &str) -> Option<Rc<LoadedTheme>> {
    CATALOG.with_borrow_mut(|catalog| catalog.as_mut().and_then(|c| c.ensure_full().by_id(id)))
}

#[cfg(test)]
pub(crate) fn is_full_catalog_loaded() -> bool {
    CATALOG.with_borrow(|catalog| catalog.as_ref().is_some_and(LazyCatalog::is_full_loaded))
}

pub fn diagnostics() -> Vec<String> {
    CATALOG.with_borrow_mut(|catalog| {
        catalog
            .as_mut()
            .map(|c| c.ensure_full().diagnostics.clone())
            .unwrap_or_default()
    })
}

pub fn rgba(color: [f32; 4]) -> gdk::RGBA {
    gdk::RGBA::new(color[0], color[1], color[2], color[3])
}

/// Call once at startup, before creating windows or buffers.
pub fn install() {
    install_at(
        &themes::user_directory(),
        Some(&themes::default_path()),
        &data_home().join("based/styles"),
    );
}

/// Startup only. Tests supply isolated paths and disable preference reads.
pub(crate) fn install_at(user_dir: &Path, state_path: Option<&Path>, styles_dir: &Path) {
    let mut catalog = LazyCatalog::new(user_dir.to_path_buf(), styles_dir.to_path_buf());
    let mut requested_id = None;
    if let Some(path) = state_path {
        match read_utf8_limited(path, MAX_STATE_BYTES) {
            Ok(text) => {
                requested_id = themes::selected_id(&text);
            }
            Err(ReadError::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => catalog
                .diagnostics
                .push(format!("{}: {err}; using Based Dark", path.display())),
        }
    }
    let selected = match requested_id {
        Some(id) => match catalog.load_selected(&id) {
            Some(theme) => theme,
            None => {
                catalog
                    .diagnostics
                    .push(format!("Saved theme {id} is unavailable; using Based Dark"));
                catalog.ensure_builtin(true)
            }
        },
        None => catalog.ensure_builtin(true),
    };
    catalog.emit_new_diagnostics();
    CATALOG.with_borrow_mut(|value| *value = Some(catalog));
    CURRENT.with_borrow_mut(|value| *value = Some(selected.clone()));
    apply_color_scheme(&selected);
}

/// Switch every window without filesystem reads or persistence.
pub fn apply(theme: Rc<LoadedTheme>) {
    CURRENT.with_borrow_mut(|current| *current = Some(theme.clone()));
    apply_color_scheme(&theme);
    let buffers: Vec<sourceview5::Buffer> = BUFFERS.with_borrow_mut(|buffers| {
        buffers.retain(|weak| weak.upgrade().is_some());
        buffers.iter().filter_map(|weak| weak.upgrade()).collect()
    });
    for buffer in &buffers {
        set_scheme(buffer, &theme);
    }
    reload_css();
    // Move callbacks out before invoking them: signal callbacks may register more.
    let listeners = LISTENERS.with_borrow_mut(std::mem::take);
    let mut live: Vec<_> = listeners
        .into_iter()
        .filter(|listener| listener())
        .collect();
    LISTENERS.with_borrow_mut(|listeners| {
        live.append(listeners);
        *listeners = live;
    });
}

pub fn on_change(listener: impl Fn() -> bool + 'static) {
    LISTENERS.with_borrow_mut(|listeners| listeners.push(Box::new(listener)));
}

/// Listen for content font changes only. Returning false unregisters.
pub fn on_appearance(listener: impl Fn() -> bool + 'static) {
    APPEARANCE_LISTENERS.with_borrow_mut(|listeners| listeners.push(Box::new(listener)));
}

fn apply_color_scheme(theme: &LoadedTheme) {
    adw::StyleManager::default().set_color_scheme(if theme.dark {
        adw::ColorScheme::ForceDark
    } else {
        adw::ColorScheme::ForceLight
    });
}

/// Fill stylesheet placeholders without requiring a display.
pub fn stylesheet(appearance: &Appearance, palette: &Palette) -> String {
    let gutter_fallback = palette
        .gutter_fallback
        .as_deref()
        .map(|color| format!("color: {color};"))
        .unwrap_or_default();
    STYLESHEET
        .replace("{{content_class}}", CONTENT_CLASS)
        .replace("{{preview_font_class}}", PREVIEW_FONT_CLASS)
        .replace(
            "{{font_family}}",
            &css_font_family(appearance.font_family()),
        )
        .replace("{{font_size}}", &appearance.font_size_pt().to_string())
        .replace("{{accent}}", &palette.accent)
        .replace("{{dirty_header_bg}}", &palette.dirty_header_bg)
        .replace("{{gutter_fallback}}", &gutter_fallback)
        .replace("{{explorer_bg}}", &palette.explorer_bg)
        .replace("{{document_fg}}", &palette.preview.text)
        .replace(
            "{{md_line_px}}",
            &markdown_line_px(appearance.font_size_pt()).to_string(),
        )
        .replace(
            "{{md_table_radius_px}}",
            &scaled_px(6.0, appearance.font_size_pt()).to_string(),
        )
}

/// Render a comma-separated family list as CSS. Unquoted names with digit-led
/// tokens (for example `Foo 2`) are not valid CSS identifiers, so all
/// non-generic names are quoted. Generic families must stay unquoted.
fn css_font_family(families: &str) -> String {
    const GENERIC: &[&str] = &[
        "serif",
        "sans-serif",
        "cursive",
        "fantasy",
        "monospace",
        "system-ui",
        "ui-serif",
        "ui-sans-serif",
        "ui-monospace",
        "ui-rounded",
        "emoji",
        "math",
        "fangsong",
    ];
    families
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(|name| {
            if GENERIC
                .iter()
                .any(|generic| name.eq_ignore_ascii_case(generic))
            {
                name.to_string()
            } else {
                format!("\"{name}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn install_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&stylesheet(&appearance(), &current().palette));
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    CSS.with_borrow_mut(|css| *css = Some(provider));
}

/// Current application-wide appearance settings. Reading never accesses the filesystem.
pub fn appearance() -> Appearance {
    APPEARANCE.with_borrow(Clone::clone)
}

/// Apply appearance settings without changing theme, document text or persistence.
pub fn apply_appearance(value: Appearance) {
    let font_changed = APPEARANCE.with_borrow_mut(|current| {
        let changed = current.font_family() != value.font_family()
            || current.font_size_pt() != value.font_size_pt();
        *current = value;
        changed
    });
    if font_changed {
        reload_css();
    }
    notify_appearance();
}

fn notify_appearance() {
    // Move callbacks out before invoking them: they may register more.
    let listeners = APPEARANCE_LISTENERS.with_borrow_mut(std::mem::take);
    let mut live: Vec<_> = listeners
        .into_iter()
        .filter(|listener| listener())
        .collect();
    APPEARANCE_LISTENERS.with_borrow_mut(|listeners| {
        live.append(listeners);
        *listeners = live;
    });
}

fn reload_css() {
    CSS.with_borrow(|css| {
        if let Some(provider) = css {
            provider.load_from_string(&stylesheet(&appearance(), &current().palette));
        }
    });
}

pub fn markdown_line_px(font_size_pt: u32) -> u32 {
    (font_size_pt / 12).max(1)
}

pub fn scaled_px(base_at_12pt: f64, font_size_pt: u32) -> i32 {
    (base_at_12pt * f64::from(font_size_pt) / 12.0)
        .round()
        .max(1.0) as i32
}

pub fn content_px(base_at_12pt: f64) -> i32 {
    scaled_px(base_at_12pt, appearance().font_size_pt())
}

pub fn apply_editor_margins(view: &sourceview5::View) {
    view.set_left_margin(content_px(8.0));
    view.set_top_margin(content_px(6.0));
    view.set_bottom_margin(content_px(6.0));
}

pub fn apply_content_view(view: &sourceview5::View) {
    view.add_css_class(CONTENT_CLASS);
}

/// Register buffers weakly so future changes restyle them without keeping them alive.
pub fn apply_scheme(buffer: &sourceview5::Buffer) {
    BUFFERS.with_borrow_mut(|buffers| {
        buffers.retain(|weak| weak.upgrade().is_some());
        if !buffers
            .iter()
            .any(|weak| weak.upgrade().as_ref() == Some(buffer))
        {
            buffers.push(buffer.downgrade());
        }
    });
    set_scheme(buffer, &current());
}

fn set_scheme(buffer: &sourceview5::Buffer, theme: &LoadedTheme) {
    buffer.set_style_scheme(theme.scheme.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_families_are_safe_css_identifiers() {
        assert_eq!(
            css_font_family("Fira Code, monospace"),
            "\"Fira Code\", monospace"
        );
        assert_eq!(css_font_family("Foo 2, serif"), "\"Foo 2\", serif");
        assert_eq!(css_font_family("  "), "");
    }

    #[test]
    fn stylesheet_fills_every_placeholder_in_both_modes() {
        for dark in [false, true] {
            let (palette, _) = super::super::theme_palette::resolve(None, dark, None);
            let appearance = Appearance::new("Fira Code, monospace", 18).unwrap();
            let css = stylesheet(&appearance, &palette);
            assert!(!css.contains("{{"));
            assert!(!css.contains("}}"));
            assert!(css.contains("font-family: \"Fira Code\", monospace;"));
            assert!(css.contains("font-size: 18pt;"));
            assert!(css.contains(PREVIEW_FONT_CLASS));
            assert!(css.contains("border gutter"));
            assert!(css.contains("color: rgba("));
            assert!(css.contains("tabbar tab:selected"));
            assert!(css.contains(&palette.dirty_header_bg));
            assert!(css.contains(&palette.explorer_bg));
            assert!(css.contains(&palette.preview.text));
            assert!(css.contains("min-height: 1px;"));
            assert!(css.contains("border-radius: 9px;"));
            assert!(css.contains(
                ".diff-pane-header {\n    border-bottom: 1px solid alpha(currentColor, 0.2);\n}"
            ));
            assert!(css.contains(
                ".based-plain-scroll > undershoot.top,\n.based-plain-scroll > undershoot.bottom,\n.based-plain-scroll > undershoot.left,\n.based-plain-scroll > undershoot.right,\n.based-plain-scroll > overshoot.top,\n.based-plain-scroll > overshoot.bottom,\n.based-plain-scroll > overshoot.left,\n.based-plain-scroll > overshoot.right {\n    background: none;\n    box-shadow: none;\n}"
            ));
        }
    }

    #[test]
    fn markdown_preview_line_thickness_and_table_radius_scale_with_font_size() {
        for (pt, expected_px) in [
            (6, 1),
            (12, 1),
            (18, 1),
            (23, 1),
            (24, 2),
            (35, 2),
            (36, 3),
            (47, 3),
            (48, 4),
        ] {
            assert_eq!(markdown_line_px(pt), expected_px, "{pt}pt");
        }
        let (palette, _) = super::super::theme_palette::resolve(None, true, None);
        for (pt, line_px, radius_px) in [(12, 1, 6), (24, 2, 12), (36, 3, 18), (48, 4, 24)] {
            let appearance = Appearance::new("monospace", pt).unwrap();
            let css = stylesheet(&appearance, &palette);
            assert!(css.contains(&format!("min-height: {line_px}px;")));
            assert!(css.contains(&format!(
                "border: {line_px}px solid alpha(currentColor, 0.18);"
            )));
            assert!(css.contains(&format!("border-radius: {radius_px}px;")));
            assert!(css.contains(&format!(
                "border-right: {line_px}px solid alpha(currentColor, 0.10);"
            )));
            assert!(css.contains(&format!(
                "border-bottom: {line_px}px solid alpha(currentColor, 0.20);"
            )));
        }
    }
}
