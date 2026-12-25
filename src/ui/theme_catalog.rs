//! Lazy and full scheme loading. Each candidate has an isolated manager.

use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::theme_palette::{self, Palette};
use crate::core::{
    fsutil::{atomic_write_if_changed, read_utf8_limited},
    themes::{self, Theme},
};

/// Upper bound on a user bundle's `scheme.xml`. Real GtkSourceView schemes are
/// a few kilobytes; bounding the read keeps a huge or special file from
/// hanging or exhausting memory at startup.
const MAX_SCHEME_BYTES: u64 = 1024 * 1024;

const SCHEMES: [(&str, &str); 2] = [
    ("based-dark", include_str!("../../assets/based-dark.xml")),
    ("based-light", include_str!("../../assets/based-light.xml")),
];

pub struct LoadedTheme {
    pub definition: Theme,
    pub scheme: Option<sourceview5::StyleScheme>,
    pub palette: Palette,
    // Retain the manager (and parent schemes) for the catalog's lifetime.
    _manager: sourceview5::StyleSchemeManager,
}

impl Deref for LoadedTheme {
    type Target = Theme;
    fn deref(&self) -> &Theme {
        &self.definition
    }
}

pub struct Catalog {
    pub entries: Vec<Rc<LoadedTheme>>,
    pub diagnostics: Vec<String>,
}

/// Built-in and user-theme catalog that loads only the active theme at startup
/// and discovers/loads the remaining themes on first full-catalog access.
pub(crate) struct LazyCatalog {
    user_dir: PathBuf,
    styles_dir: PathBuf,
    builtins: [Option<Rc<LoadedTheme>>; 2],
    /// Startup-loaded user theme, keyed by `(theme_id, scheme_xml_path)` so
    /// full catalog materialization reuses the exact `Rc<LoadedTheme>` without
    /// re-reading disk or duplicating its diagnostics.
    startup_user: Option<(String, PathBuf, Rc<LoadedTheme>)>,
    full: Option<Catalog>,
    pub(crate) diagnostics: Vec<String>,
    emitted_diagnostics: usize,
}

impl LazyCatalog {
    pub(crate) fn new(user_dir: PathBuf, styles_dir: PathBuf) -> Self {
        Self {
            user_dir,
            styles_dir,
            builtins: [None, None],
            startup_user: None,
            full: None,
            diagnostics: Vec::new(),
            emitted_diagnostics: 0,
        }
    }

    pub(crate) fn ensure_builtin(&mut self, dark: bool) -> Rc<LoadedTheme> {
        let index = usize::from(!dark);
        if let Some(theme) = &self.builtins[index] {
            return theme.clone();
        }
        let (theme, diags) = load_builtin(index, &self.styles_dir);
        self.diagnostics.extend(diags);
        self.builtins[index] = Some(theme.clone());
        theme
    }

    /// Resolve a requested theme ID at startup without loading unrelated
    /// built-in or user themes. Returns `None` if `id` is unavailable.
    pub(crate) fn load_selected(&mut self, id: &str) -> Option<Rc<LoadedTheme>> {
        if id == "dark" {
            return Some(self.ensure_builtin(true));
        }
        if id == "light" {
            return Some(self.ensure_builtin(false));
        }
        let (candidates, _) = themes::discover(&self.user_dir);
        for (def, path) in candidates {
            if def.id != id {
                continue;
            }
            if let Ok((theme, diags)) = load_user_candidate(def, &path, &self.styles_dir) {
                self.diagnostics.extend(diags);
                self.startup_user = Some((id.to_string(), path, theme.clone()));
                return Some(theme);
            }
        }
        None
    }

    /// Print any diagnostics added since the last flush.
    pub(crate) fn emit_new_diagnostics(&mut self) {
        for message in &self.diagnostics[self.emitted_diagnostics..] {
            eprintln!("based themes: {message}");
        }
        self.emitted_diagnostics = self.diagnostics.len();
    }

    #[cfg(test)]
    pub(crate) fn is_full_loaded(&self) -> bool {
        self.full.is_some()
    }

    pub(crate) fn ensure_full(&mut self) -> &Catalog {
        if self.full.is_none() {
            let dark = self.ensure_builtin(true);
            let light = self.ensure_builtin(false);
            let mut entries = vec![dark, light];
            let mut new_diags = Vec::new();
            let (candidates, discover_diags) = themes::discover(&self.user_dir);
            new_diags.extend(discover_diags);
            for (def, path) in candidates {
                // A broken earlier candidate must not reserve its ID.
                if entries.iter().any(|entry| entry.id == def.id) {
                    new_diags.push(format!(
                        "{}: duplicate theme id {}; ignored",
                        path.display(),
                        def.id
                    ));
                    continue;
                }
                if let Some((cached_id, cached_path, cached_theme)) = &self.startup_user
                    && *cached_id == def.id
                    && *cached_path == path
                {
                    entries.push(cached_theme.clone());
                    continue;
                }
                match load_user_candidate(def, &path, &self.styles_dir) {
                    Ok((theme, warnings)) => {
                        new_diags.extend(warnings);
                        entries.push(theme);
                    }
                    Err(err) => new_diags.push(err),
                }
            }
            self.diagnostics.extend(new_diags);
            self.emit_new_diagnostics();
            self.full = Some(Catalog {
                entries,
                diagnostics: self.diagnostics.clone(),
            });
        }
        self.full.as_ref().expect("full catalog loaded")
    }
}

#[cfg(test)]
impl Catalog {
    pub fn load(user_dir: &Path, styles_dir: &Path) -> Self {
        let mut result = Self {
            entries: Vec::new(),
            diagnostics: Vec::new(),
        };
        for index in 0..SCHEMES.len() {
            let (theme, diags) = load_builtin(index, styles_dir);
            result.diagnostics.extend(diags);
            result.entries.push(theme);
        }
        let (candidates, diagnostics) = themes::discover(user_dir);
        result.diagnostics.extend(diagnostics);
        for (def, path) in candidates {
            // A broken earlier candidate must not reserve its ID.
            if result.entries.iter().any(|entry| entry.id == def.id) {
                result.diagnostics.push(format!(
                    "{}: duplicate theme id {}; ignored",
                    path.display(),
                    def.id
                ));
                continue;
            }
            match load_user_candidate(def, &path, styles_dir) {
                Ok((theme, warnings)) => {
                    result.diagnostics.extend(warnings);
                    result.entries.push(theme);
                }
                Err(err) => result.diagnostics.push(err),
            }
        }
        result
    }

    pub fn by_id(&self, id: &str) -> Option<Rc<LoadedTheme>> {
        self.entries.iter().find(|entry| entry.id == id).cloned()
    }
}

fn finish_loaded(
    def: Theme,
    scheme: Option<sourceview5::StyleScheme>,
    manager: sourceview5::StyleSchemeManager,
    line_number_alpha: Option<f32>,
) -> (Rc<LoadedTheme>, Vec<String>) {
    let (palette, warnings) = theme_palette::resolve(scheme.as_ref(), def.dark, line_number_alpha);
    let diagnostics = warnings
        .into_iter()
        .map(|w| format!("{}: {w}", def.name))
        .collect();
    let loaded = Rc::new(LoadedTheme {
        definition: def,
        scheme,
        palette,
        _manager: manager,
    });
    (loaded, diagnostics)
}

fn load_builtin(index: usize, styles_dir: &Path) -> (Rc<LoadedTheme>, Vec<String>) {
    let def = themes::builtins()
        .into_iter()
        .nth(index)
        .expect("builtin theme index in range");
    let (id, xml) = SCHEMES[index];
    let mut diagnostics = Vec::new();
    let path = styles_dir.join(format!("{id}.xml"));
    let (xml, line_number_alpha) = prepare_scheme_xml(xml);
    let needs_system_paths = xml.contains("parent-scheme");
    let mut manager = sourceview5::StyleSchemeManager::new();
    let scheme = match atomic_write_if_changed(&path, &xml, true) {
        Ok(_) => load_file(&manager, &path, id, &path, needs_system_paths),
        Err(err) => Err(format!("{}: {err}", path.display())),
    };
    let scheme = match scheme {
        Ok(scheme) => Some(scheme),
        Err(err) => {
            diagnostics.push(format!("{}: {err}; using system fallback", def.name));
            // Fallback needs the system style search paths.
            manager = sourceview5::StyleSchemeManager::new();
            manager.scheme(if def.dark { "Adwaita-dark" } else { "Adwaita" })
        }
    };
    if scheme.is_none() {
        diagnostics.push(format!("{}: no fallback scheme available", def.name));
    }
    let (loaded, warnings) = finish_loaded(def, scheme, manager, line_number_alpha);
    diagnostics.extend(warnings);
    (loaded, diagnostics)
}

fn load_user_candidate(
    def: Theme,
    path: &Path,
    styles_dir: &Path,
) -> Result<(Rc<LoadedTheme>, Vec<String>), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(format!(
                "{}: symlinked scheme.xml is ignored",
                path.display()
            ));
        }
        Ok(_) => {}
        Err(err) => return Err(format!("{}: {err}", path.display())),
    }
    let xml = read_utf8_limited(path, MAX_SCHEME_BYTES)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let (sanitized, line_number_alpha) = prepare_scheme_xml(&xml);
    let load_path = if sanitized != xml {
        let cached = styles_dir.join(format!("{}.xml", def.scheme_id));
        atomic_write_if_changed(&cached, &sanitized, true)
            .map_err(|err| format!("{}: {err}", cached.display()))?;
        cached
    } else {
        path.to_path_buf()
    };
    let needs_system_paths = sanitized.contains("parent-scheme");
    let manager = sourceview5::StyleSchemeManager::new();
    let scheme = load_file(
        &manager,
        &load_path,
        &def.scheme_id,
        path,
        needs_system_paths,
    )?;
    Ok(finish_loaded(def, Some(scheme), manager, line_number_alpha))
}

fn load_file(
    manager: &sourceview5::StyleSchemeManager,
    path: &Path,
    id: &str,
    source: &Path,
    include_system_paths: bool,
) -> Result<sourceview5::StyleScheme, String> {
    // Pass the exact file, not its whole directory. System defaults are only
    // kept on the search path when the scheme declares a `parent-scheme`,
    // avoiding a scan of system style XMLs for self-contained schemes; other
    // user bundles never enter this manager.
    let absolute = fs::canonicalize(path).map_err(|e| format!("{}: {e}", source.display()))?;
    let filename = absolute
        .to_str()
        .ok_or_else(|| format!("{}: non-UTF-8 path", source.display()))?;
    if include_system_paths {
        manager.prepend_search_path(filename);
    } else {
        manager.set_search_path(&[filename]);
    }
    let scheme = manager.scheme(id).ok_or_else(|| {
        format!(
            "{}: missing/invalid scheme {id} (including parent resolution)",
            source.display()
        )
    })?;
    let actual = scheme
        .filename()
        .and_then(|p| fs::canonicalize(p.as_str()).ok());
    if actual.as_ref() != Some(&absolute) {
        return Err(format!(
            "{}: scheme {id} resolved from another file; ignored",
            source.display()
        ));
    }
    Ok(scheme)
}

/// Remove a based line-number opacity sentinel from the XML before
/// GtkSourceView sees it, and return the requested alpha.
///
/// `auto` and a blank value mean 50%. `NN%` means NN% opacity. Invalid
/// percentages are treated as `auto` so they are never passed to
/// GtkSourceView as invalid colours.
fn prepare_scheme_xml(xml: &str) -> (String, Option<f32>) {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    let mut alpha = None;
    while let Some(start) = find_style_start(rest) {
        let (before, after) = rest.split_at(start);
        out.push_str(before);
        let Some(end) = find_tag_end(after) else {
            out.push_str(after);
            return (out, alpha);
        };
        let (tag, remaining) = after.split_at(end + 1);
        let is_line_numbers =
            attribute_value(tag, "name").is_some_and(|(value, _)| value == "line-numbers");
        let sentinel = is_line_numbers
            .then(|| attribute_value(tag, "foreground"))
            .flatten()
            .and_then(|(value, range)| parse_line_number_alpha(value).map(|a| (a, range)));
        if let Some((requested, (start, end))) = sentinel {
            alpha = Some(requested);
            out.push_str(&tag[..start]);
            out.push_str(&tag[end..]);
        } else {
            out.push_str(tag);
        }
        rest = remaining;
    }
    out.push_str(rest);
    (out, alpha)
}

fn find_style_start(xml: &str) -> Option<usize> {
    let mut search = 0;
    while search < xml.len() {
        let tail = &xml[search..];
        let next_comment = tail.find("<!--");
        let next_style = tail.find("<style");
        match (next_comment, next_style) {
            (Some(comment), Some(style)) if comment < style => {
                let comment_body = search + comment + "<!--".len();
                let end = xml[comment_body..].find("-->")?;
                search = comment_body + end + "-->".len();
            }
            (_, Some(relative)) => {
                let index = search + relative;
                if xml
                    .as_bytes()
                    .get(index + "<style".len())
                    .is_some_and(|byte| byte.is_ascii_whitespace())
                {
                    return Some(index);
                }
                search = index + "<style".len();
            }
            _ => return None,
        }
    }
    None
}

fn find_tag_end(tag: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (index, byte) in tag.bytes().enumerate() {
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
        } else if byte == b'>' {
            return Some(index);
        }
    }
    None
}

/// Find a quoted XML attribute and its full span, including the whitespace
/// immediately before it. The theme schema is simple enough for this targeted
/// scan; style values are not entity-decoded.
fn attribute_value<'a>(tag: &'a str, name: &str) -> Option<(&'a str, (usize, usize))> {
    let bytes = tag.as_bytes();
    let mut pos = 0;
    // Skip the opening tag name (e.g. `<style`).
    while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
        pos += 1;
    }
    while pos < bytes.len() {
        let ws_start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] == b'>' || bytes[pos] == b'/' {
            break;
        }
        let name_start = pos;
        while pos < bytes.len()
            && !bytes[pos].is_ascii_whitespace()
            && bytes[pos] != b'='
            && bytes[pos] != b'>'
            && bytes[pos] != b'/'
        {
            pos += 1;
        }
        let attr_name = &tag[name_start..pos];
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            continue;
        }
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if pos >= bytes.len() || (bytes[pos] != b'"' && bytes[pos] != b'\'') {
            break;
        }
        let quote = bytes[pos];
        let content_start = pos + 1;
        let content_len = tag[content_start..].find(quote as char)?;
        let content_end = content_start + content_len;
        if attr_name == name {
            return Some((
                &tag[content_start..content_end],
                (ws_start, content_end + 1),
            ));
        }
        pos = content_end + 1;
    }
    None
}

fn parse_line_number_alpha(value: &str) -> Option<f32> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        return Some(0.5);
    }
    let percent = value.strip_suffix('%')?;
    let alpha = percent
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|percent| *percent <= 100)
        .map_or(0.5, |percent| f32::from(percent) / 100.0);
    Some(alpha)
}

/// Called on the existing GTK smoke-test thread, with a temporary root.
#[cfg(test)]
pub(crate) fn smoke_at(root: &Path) {
    use sourceview5::prelude::*;
    let users = root.join("users");
    let bundle = |folder: &str, id: &str, xml: Option<&str>| {
        let dir = users.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("theme.conf"),
            format!("id = {id}\nname = {folder}\ndescription = Test\nmode = dark\n"),
        )
        .unwrap();
        if let Some(xml) = xml {
            fs::write(dir.join("scheme.xml"), xml).unwrap();
        }
    };
    let cola = include_str!("../../examples/themes/cola-n-cream/scheme.xml");
    bundle("00-missing", "cola-n-cream", None);
    bundle("01-good", "cola-n-cream", Some(cola));
    bundle("02-duplicate", "cola-n-cream", Some(cola));
    bundle("03-invalid", "invalid", Some("<not-xml"));
    bundle("04-wrong-id", "wrong", Some(cola));
    bundle(
        "05-inherited",
        "inherited",
        Some(
            r##"<?xml version="1.0"?>
<style-scheme id="user-inherited" name="Inherited" version="1.0" parent-scheme="Adwaita-dark">
<color name="sample" value="#ffcc99"/>
<style name="line-numbers" foreground="sample" background="#101010"/>
<style name="based:accent" foreground="sample"/>
</style-scheme>"##,
        ),
    );
    bundle("06-reserved", "dark", Some(cola));
    bundle(
        "07-parent",
        "parent",
        Some(
            r#"<style-scheme id="user-parent" name="Broken parent" version="1.0" parent-scheme="not-a-real-parent"/>"#,
        ),
    );
    bundle(
        "08-review",
        "review",
        Some(
            r##"<style-scheme id="user-review" name="Review overrides" version="1.0">
<style name="text" foreground="#000000" background="#ffffff"/>
<style name="custom:review" foreground="#eeeeaa" background="#123456"/>
<style name="based:hunk" use-style="custom:review"/>
<style name="based:focused-hunk" foreground="#ffffff"/>
<style name="based:focused-word" foreground="#ffffff" background="#ffffff"/>
</style-scheme>"##,
        ),
    );
    bundle(
        "09-auto",
        "auto",
        Some(
            r##"<style-scheme id="user-auto" name="Auto line numbers" version="1.0">
<style name="text" foreground="#ffffff" background="#000000"/>
<style name="current-line-number" foreground="#ffcc99"/>
<style name="line-numbers" foreground="auto" background="#101010"/>
</style-scheme>"##,
        ),
    );
    bundle(
        "10-percent",
        "percent",
        Some(
            r##"<style-scheme id="user-percent" name="Percent line numbers" version="1.0">
<style name="text" foreground="#ffffff" background="#000000"/>
<style name="current-line-number" foreground="#ffcc99"/>
<style name="line-numbers" foreground="70%" background="#101010"/>
</style-scheme>"##,
        ),
    );
    bundle(
        "11-bold-off",
        "bold-off",
        Some(
            r##"<style-scheme id="user-bold-off" name="No bold line numbers" version="1.0">
<style name="text" foreground="#ffffff" background="#000000"/>
<style name="current-line-number" foreground="#ffcc99" bold="false"/>
<style name="line-numbers" foreground="#888888" background="#101010"/>
</style-scheme>"##,
        ),
    );
    let catalog = Catalog::load(&users, &root.join("styles"));
    assert_eq!(
        catalog
            .entries
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>(),
        [
            "dark",
            "light",
            "cola-n-cream",
            "inherited",
            "review",
            "auto",
            "percent",
            "bold-off"
        ]
    );
    let user = catalog.by_id("cola-n-cream").unwrap();
    assert_eq!(user.name, "01-good");
    assert_eq!(user.palette.preview.background, "#f6ead8");
    assert_eq!(user.scheme.as_ref().unwrap().id(), "user-cola-n-cream");
    let inherited = catalog.by_id("inherited").unwrap();
    let parent = sourceview5::StyleSchemeManager::new()
        .scheme("Adwaita-dark")
        .unwrap();
    let (parent_palette, _) = theme_palette::resolve(Some(&parent), true, None);
    assert_eq!(
        inherited.palette.preview.background,
        parent_palette.preview.background
    );
    assert_eq!(inherited.palette.preview.gutter_background, "#101010");
    assert_eq!(inherited.palette.preview.gutter_text, "#ffcc99");
    assert!(inherited.palette.dirty_header_bg.contains("#ffcc99"));
    let auto = catalog.by_id("auto").unwrap();
    assert_eq!(auto.palette.preview.gutter_background, "#101010");
    assert_eq!(
        auto.palette.preview.gutter_text,
        "rgba(255, 204, 153, 0.50)"
    );
    assert_eq!(
        auto.palette.gutter_fallback.as_deref(),
        Some("rgba(255, 204, 153, 0.50)")
    );
    assert!(
        auto.palette.line_number_strong_bold,
        "an unset current-line-number bold is bold, matching the editor"
    );
    let percent = catalog.by_id("percent").unwrap();
    assert_eq!(
        percent.palette.preview.gutter_text,
        "rgba(255, 204, 153, 0.70)"
    );
    assert_eq!(
        percent.palette.gutter_fallback.as_deref(),
        Some("rgba(255, 204, 153, 0.70)")
    );
    let bold_off = catalog.by_id("bold-off").unwrap();
    assert!(
        !bold_off.palette.line_number_strong_bold,
        "an explicit current-line-number bold=false must be respected"
    );
    let review = catalog.by_id("review").unwrap();
    // Effective use-style values are kept exactly, even over a white editor.
    assert_eq!(
        super::theme::rgba(review.palette.hunk.background),
        gtk::gdk::RGBA::parse("#123456").unwrap()
    );
    assert_eq!(
        super::theme::rgba(review.palette.hunk.foreground),
        gtk::gdk::RGBA::parse("#eeeeaa").unwrap()
    );
    for (style, expected) in [
        (&review.palette.word, "#8a5a00"),
        (&review.palette.focused_hunk, "#702020"),
        (&review.palette.focused_word, "#ad3030"),
    ] {
        assert_eq!(
            super::theme::rgba(style.background),
            gtk::gdk::RGBA::parse(expected).unwrap()
        );
        assert_eq!(style.foreground, [1.0; 4]);
    }
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|m| m.contains("based:focused-hunk") && m.contains("unset"))
    );
    assert!(
        catalog
            .diagnostics
            .iter()
            .any(|m| m.contains("based:focused-word") && m.contains("contrast"))
    );
    let messages = catalog.diagnostics.join("\n");
    let (light_review, warnings) = theme_palette::resolve(review.scheme.as_ref(), false, None);
    // Valid explicit XML overrides remain exact even in a different declared mode.
    assert_eq!(light_review.hunk.foreground, review.palette.hunk.foreground);
    assert_eq!(light_review.hunk.background, review.palette.hunk.background);
    // Missing fields/styles and low-contrast pairs use the light standards.
    for (style, expected) in [
        (&light_review.word, "#ffd477"),
        (&light_review.focused_hunk, "#fad6d6"),
        (&light_review.focused_word, "#f39a9a"),
    ] {
        assert_eq!(style.foreground, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            super::theme::rgba(style.background),
            gtk::gdk::RGBA::parse(expected).unwrap()
        );
    }
    assert!(warnings.iter().any(|m| m.contains("contrast")));
    let light = catalog.by_id("light").unwrap();
    for (style, expected) in [
        (&light.palette.hunk, "#fff0c2"),
        (&light.palette.word, "#ffd477"),
        (&light.palette.focused_hunk, "#fad6d6"),
        (&light.palette.focused_word, "#f39a9a"),
    ] {
        assert_eq!(style.foreground, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            super::theme::rgba(style.background),
            gtk::gdk::RGBA::parse(expected).unwrap()
        );
    }
    for fragment in [
        "00-missing",
        "duplicate theme id",
        "03-invalid",
        "04-wrong-id",
        "reserved id",
        "07-parent",
    ] {
        assert!(messages.contains(fragment), "{messages}");
    }
    for theme in &catalog.entries {
        for style in [
            &theme.palette.hunk,
            &theme.palette.word,
            &theme.palette.focused_hunk,
            &theme.palette.focused_word,
        ] {
            let fg = super::theme::rgba(style.foreground);
            let bg = super::theme::rgba(style.background);
            assert!(theme_palette::contrast(&fg, &bg) >= 4.5);
        }
        let buffer = sourceview5::Buffer::new(None);
        buffer.set_style_scheme(theme.scheme.as_ref());
        assert_eq!(buffer.style_scheme(), theme.scheme);
    }
    // The live catalog owns its loaded objects: disk changes wait until restart.
    fs::write(users.join("01-good/scheme.xml"), "broken now").unwrap();
    assert_eq!(user.palette.preview.background, "#f6ead8");
    assert_eq!(user.scheme.as_ref().unwrap().id(), "user-cola-n-cream");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_number_sentinels_are_removed_and_parsed() {
        for (value, alpha) in [
            ("auto", 0.5),
            ("70%", 0.7),
            ("0%", 0.0),
            ("100%", 1.0),
            ("101%", 0.5),
            ("bad%", 0.5),
            ("", 0.5),
        ] {
            let xml = format!(
                r##"<style name="line-numbers" foreground="{value}" background="#101010"/>"##
            );
            let (prepared, parsed) = prepare_scheme_xml(&xml);
            assert_eq!(parsed, Some(alpha), "{value}");
            assert!(!prepared.contains("foreground="), "{value}: {prepared}");
            assert!(prepared.contains(r##"background="#101010""##));
        }
    }

    #[test]
    fn builtin_schemes_are_unchanged() {
        for (_, xml) in SCHEMES {
            let (prepared, alpha) = prepare_scheme_xml(xml);
            assert_eq!(prepared, xml);
            assert_eq!(alpha, None);
        }
    }

    #[test]
    fn explicit_line_number_colours_and_other_styles_are_untouched() {
        let xml = r##"<style name="line-numbers" foreground="#ffcc99" background="#101010"/>
<style name="current-line-number" foreground="auto"/>"##;
        let (prepared, alpha) = prepare_scheme_xml(xml);
        assert_eq!(alpha, None);
        assert_eq!(prepared, xml);
    }

    #[test]
    fn sentinel_scan_handles_attribute_order_quotes_and_line_breaks() {
        let xml = r##"<style
    name="line-numbers"
    background="#101010"
    foreground='70%'
/>"##;
        let (prepared, alpha) = prepare_scheme_xml(xml);
        assert_eq!(alpha, Some(0.7));
        assert!(!prepared.contains("foreground="));
        assert!(prepared.contains("background=\"#101010\""));
        assert!(prepared.contains("name=\"line-numbers\""));
    }

    #[test]
    fn sentinel_scan_ignores_xml_comments_and_quoted_attributes() {
        let xml = r##"<!-- <style name="line-numbers" foreground="70%"/> -->
<style name="line-numbers" background="#101010" foreground="#888888"/>"##;
        let (prepared, alpha) = prepare_scheme_xml(xml);
        assert_eq!(alpha, None);
        assert_eq!(prepared, xml);
    }
}
