//! Read-only Markdown presentation view for a document tab.
//!
//! Renders a parsed `core::markdown::Document` into a `sourceview5::View`
//! (with syntax highlighting disabled) using `gtk::TextTag`s for typography
//! and embedded `TextChildAnchor` widgets for GFM tables and horizontal rules.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::translate::IntoGlib;
use gtk::{gdk, glib, pango};
use sourceview5::prelude::*;

use crate::core::markdown::{self, Alignment, Block, Document, Inline, InlineStyle, ListItem};
use crate::core::textstats::format_thousands;
use crate::ui::theme;

const MARKDOWN_VIEW_CLASS: &str = "based-markdown-view";
const NO_MATCH_CLASS: &str = "based-search-no-match";
const MAX_PREPOPULATE_CHARS: usize = 256;
const BASE_VIEW_MARGIN: f64 = 28.0;

const TAG_H1: &str = "md-h1";
const TAG_H2: &str = "md-h2";
const TAG_H3: &str = "md-h3";
const TAG_H4: &str = "md-h4";
const TAG_H5: &str = "md-h5";
const TAG_H6: &str = "md-h6";
const TAG_PARAGRAPH: &str = "md-paragraph";
const TAG_STRONG: &str = "md-strong";
const TAG_EMPHASIS: &str = "md-emphasis";
const TAG_STRIKETHROUGH: &str = "md-strikethrough";
const TAG_INLINE_CODE: &str = "md-inline-code";
const TAG_CODE_BLOCK: &str = "md-code-block";
const TAG_CODE_INFO: &str = "md-code-info";
const TAG_BLOCKQUOTE: &str = "md-blockquote";
const TAG_LINK: &str = "md-link";
const TAG_LIST_MARKER: &str = "md-list-marker";
const TAG_RULE: &str = "md-rule";
const TAG_BLOCK_END: &str = "md-block-end";

#[derive(Clone, Debug)]
struct LinkSpan {
    start_offset: i32,
    end_offset: i32,
    dest: String,
}

struct PreviewSearch {
    bar: gtk::SearchBar,
    entry: gtk::SearchEntry,
    match_count: gtk::Label,
    match_case: gtk::ToggleButton,
    whole_word: gtk::ToggleButton,
    context: sourceview5::SearchContext,
    settings: sourceview5::SearchSettings,
    anchor_offset: Cell<i32>,
    skip_next_incremental_select: Cell<bool>,
}

pub struct MarkdownPage {
    pub root: gtk::Box,
    pub view: sourceview5::View,
    pub context_menu: gtk::PopoverMenu,
    buffer: sourceview5::Buffer,
    scroller: gtk::ScrolledWindow,
    search: PreviewSearch,
    links: RefCell<Vec<LinkSpan>>,
    /// Embedded widgets (rules and tables) whose width tracks the viewport.
    embedded_rules: RefCell<Vec<gtk::Separator>>,
    embedded_tables: RefCell<Vec<gtk::Box>>,
    /// Last rendered source hash/text so switching back to preview without edits
    /// preserves scroll position and avoids re-rendering.
    rendered_source: RefCell<Option<String>>,
    /// Currently hovered link destination (to avoid redundant cursor updates).
    hovering_link: Cell<bool>,
}

impl MarkdownPage {
    pub(crate) fn scroller(&self) -> &gtk::ScrolledWindow {
        &self.scroller
    }

    pub fn new(on_open_link: impl Fn(&str) + 'static) -> Rc<Self> {
        let buffer = sourceview5::Buffer::new(None);
        buffer.set_highlight_syntax(false);
        buffer.set_language(None);
        buffer.set_highlight_matching_brackets(false);
        theme::apply_scheme(&buffer);
        install_tags(&buffer);

        let view = sourceview5::View::with_buffer(&buffer);
        theme::apply_content_view(&view);
        view.add_css_class(MARKDOWN_VIEW_CLASS);
        view.set_monospace(true);
        view.set_editable(false);
        view.set_cursor_visible(false);
        view.set_show_line_numbers(false);
        view.set_highlight_current_line(false);
        view.set_wrap_mode(gtk::WrapMode::WordChar);
        view.set_hexpand(true);
        view.set_vexpand(true);

        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("based-plain-scroll");
        // Keep focus on the preview view itself so dismissing its context menu
        // returns keyboard focus to the view rather than the enclosing scroller.
        scroller.set_focusable(false);
        scroller.set_child(Some(&view));
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);

        let search = build_search(&buffer);

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);

        let status_right = gtk::Label::new(Some("Markdown Preview"));
        status_right.add_css_class("dim-label");
        // Clicking the status-bar label exits Markdown Preview (toggling
        // `win.markdown-preview` off), like the editor status bar's
        // clickable fields. No tooltip: the pointer cursor marks it.
        status_right.set_cursor_from_name(Some("pointer"));
        let exit_click = gtk::GestureClick::new();
        exit_click.set_button(gdk::BUTTON_PRIMARY);
        exit_click.connect_released(move |gesture, _, _, _| {
            if let Some(widget) = gesture.widget() {
                let _ = widget.activate_action("win.markdown-preview", None);
            }
        });
        status_right.add_controller(exit_click);

        let status_bar = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        status_bar.add_css_class("status-bar");
        status_bar.append(&spacer);
        status_bar.append(&status_right);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&search.bar);
        root.append(&scroller);
        root.append(&status_bar);
        root.set_hexpand(true);
        root.set_vexpand(true);

        let context_menu = crate::ui::install_readonly_view_context_menu(&view, &root);

        let page = Rc::new(Self {
            root,
            view,
            context_menu,
            buffer,
            scroller,
            search,
            links: RefCell::new(Vec::new()),
            embedded_rules: RefCell::new(Vec::new()),
            embedded_tables: RefCell::new(Vec::new()),
            rendered_source: RefCell::new(None),
            hovering_link: Cell::new(false),
        });

        page.apply_theme_tags();
        page.connect_search_signals();
        page.connect_link_interaction(Rc::new(on_open_link));
        page.connect_theme_listeners();
        page.connect_resize_sync();

        page
    }

    /// Render `source` if it has changed since the last render.
    /// Returns `true` if the buffer was re-rendered.
    pub fn render_if_changed(self: &Rc<Self>, source: &str) -> bool {
        if self.rendered_source.borrow().as_deref() == Some(source) {
            self.sync_embedded_widths();
            return false;
        }
        let doc = markdown::parse(source);
        self.render_document(&doc);
        *self.rendered_source.borrow_mut() = Some(source.to_string());
        true
    }

    /// Force a re-render (e.g., if needed after external reload).
    pub fn reset(&self) {
        *self.rendered_source.borrow_mut() = None;
        self.links.borrow_mut().clear();
        self.embedded_rules.borrow_mut().clear();
        self.embedded_tables.borrow_mut().clear();
        self.buffer.set_text("");
    }

    pub fn is_search_open(&self) -> bool {
        self.search.bar.is_search_mode()
    }

    pub fn search_entry(&self) -> &gtk::SearchEntry {
        &self.search.entry
    }

    pub fn open_search(&self) {
        let selected = self.short_selection();
        let was_open = self.search.bar.is_search_mode();
        if !was_open {
            self.search.anchor_offset.set(self.selection_start_offset());
        }
        self.search.bar.set_search_mode(true);
        self.search.context.set_highlight(true);
        if let Some(query) = selected {
            self.search.skip_next_incremental_select.set(true);
            self.search.entry.set_text(&query);
        }
        self.search.entry.grab_focus();
        self.search.entry.select_region(0, -1);
        self.update_match_count();
    }

    pub fn close_search(&self) {
        self.search.bar.set_search_mode(false);
        self.search.context.set_highlight(false);
        self.search.entry.remove_css_class(NO_MATCH_CLASS);
        self.view.grab_focus();
    }

    pub fn find_next(&self) -> bool {
        self.step_search(true)
    }

    pub fn find_previous(&self) -> bool {
        self.step_search(false)
    }

    fn render_document(self: &Rc<Self>, doc: &Document) {
        self.links.borrow_mut().clear();
        self.embedded_rules.borrow_mut().clear();
        self.embedded_tables.borrow_mut().clear();
        self.buffer.set_text("");

        let mut links = Vec::new();
        let mut rules = Vec::new();
        let mut tables = Vec::new();
        let mut renderer = BufferRenderer {
            view: &self.view,
            buffer: &self.buffer,
            links: &mut links,
            rules: &mut rules,
            tables: &mut tables,
            has_content: false,
            quote_depth: 0,
            list_depth: 0,
        };
        renderer.render_blocks(&doc.blocks);

        *self.links.borrow_mut() = links;
        *self.embedded_rules.borrow_mut() = rules;
        *self.embedded_tables.borrow_mut() = tables;
        self.sync_embedded_widths();
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(page) = weak.upgrade() {
                page.sync_embedded_widths();
            }
        });

        let start = self.buffer.start_iter();
        self.buffer.place_cursor(&start);
        self.scroller.vadjustment().set_value(0.0);
    }

    fn apply_theme_tags(&self) {
        let current = theme::current();
        let dark = current.dark;
        let palette = &current.palette;
        let appearance = theme::appearance();
        let mono_family = appearance.font_family();
        let px = |base: f64| theme::scaled_px(base, appearance.font_size_pt());
        let base_margin = px(BASE_VIEW_MARGIN);

        self.view.set_left_margin(base_margin);
        self.view.set_right_margin(base_margin);
        self.view.set_top_margin(px(20.0));
        self.view.set_bottom_margin(base_margin);
        self.view.set_pixels_inside_wrap(px(3.0));

        let accent_rgba = gdk::RGBA::parse(&palette.accent)
            .unwrap_or_else(|_| gdk::RGBA::new(0.21, 0.52, 0.89, 1.0));
        let text_rgba = gdk::RGBA::parse(&palette.preview.text).unwrap_or_else(|_| {
            if dark {
                gdk::RGBA::new(0.90, 0.90, 0.92, 1.0)
            } else {
                gdk::RGBA::new(0.15, 0.15, 0.18, 1.0)
            }
        });
        let bg_rgba = gdk::RGBA::parse(&palette.preview.background).unwrap_or_else(|_| {
            if dark {
                gdk::RGBA::new(0.12, 0.12, 0.14, 1.0)
            } else {
                gdk::RGBA::new(0.98, 0.98, 0.99, 1.0)
            }
        });

        let code_bg = blend(bg_rgba, text_rgba, if dark { 0.10 } else { 0.06 });
        let inline_code_bg = blend(bg_rgba, text_rgba, if dark { 0.12 } else { 0.08 });
        let muted_fg = blend(bg_rgba, text_rgba, 0.68);
        let h1_fg = blend(text_rgba, accent_rgba, 0.35);

        let table = self.buffer.tag_table();
        for (name, above, below) in [
            (TAG_H1, 14.0, 10.0),
            (TAG_H2, 12.0, 8.0),
            (TAG_H3, 12.0, 6.0),
            (TAG_H4, 10.0, 4.0),
            (TAG_H5, 8.0, 4.0),
            (TAG_H6, 8.0, 4.0),
        ] {
            if let Some(tag) = table.lookup(name) {
                tag.set_pixels_above_lines(px(above));
                tag.set_pixels_below_lines(px(below));
            }
        }
        if let Some(tag) = table.lookup(TAG_H1) {
            tag.set_foreground_rgba(Some(&h1_fg));
        }
        if let Some(tag) = table.lookup(TAG_H6) {
            tag.set_foreground_rgba(Some(&muted_fg));
        }
        if let Some(tag) = table.lookup(TAG_PARAGRAPH) {
            tag.set_pixels_above_lines(px(4.0));
            tag.set_pixels_below_lines(px(12.0));
        }
        if let Some(tag) = table.lookup(TAG_INLINE_CODE) {
            tag.set_family(Some(mono_family));
            tag.set_background_rgba(Some(&inline_code_bg));
        }
        if let Some(tag) = table.lookup(TAG_CODE_BLOCK) {
            tag.set_family(Some(mono_family));
            tag.set_paragraph_background_rgba(Some(&code_bg));
            tag.set_left_margin(base_margin + px(12.0));
            tag.set_right_margin(base_margin + px(12.0));
            tag.set_pixels_above_lines(px(2.0));
            tag.set_pixels_below_lines(px(2.0));
        }
        if let Some(tag) = table.lookup(TAG_CODE_INFO) {
            tag.set_family(Some(mono_family));
            tag.set_foreground_rgba(Some(&muted_fg));
            tag.set_paragraph_background_rgba(Some(&code_bg));
            tag.set_left_margin(base_margin + px(12.0));
            tag.set_right_margin(base_margin + px(12.0));
            tag.set_pixels_above_lines(px(4.0));
            tag.set_pixels_below_lines(px(2.0));
        }
        if let Some(tag) = table.lookup(TAG_BLOCKQUOTE) {
            tag.set_foreground_rgba(Some(&muted_fg));
            tag.set_left_margin(base_margin + px(16.0));
            tag.set_pixels_above_lines(px(10.0));
            tag.set_pixels_below_lines(px(12.0));
        }
        if let Some(tag) = table.lookup(TAG_LINK) {
            tag.set_foreground_rgba(Some(&accent_rgba));
        }
        if let Some(tag) = table.lookup(TAG_LIST_MARKER) {
            tag.set_foreground_rgba(Some(&accent_rgba));
        }
        for depth in 1..=6 {
            if let Some(tag) = table.lookup(&list_depth_tag(depth)) {
                tag.set_left_margin(base_margin + px(22.0 * depth as f64));
                tag.set_indent(-px(14.0));
                tag.set_pixels_below_lines(px(6.0));
            }
        }
        if let Some(tag) = table.lookup(TAG_RULE) {
            tag.set_pixels_above_lines(px(6.0));
            tag.set_pixels_below_lines(px(6.0));
        }
        if let Some(tag) = table.lookup(TAG_BLOCK_END) {
            tag.set_pixels_below_lines(px(12.0));
        }
        for rule in self.embedded_rules.borrow().iter() {
            rule.set_margin_top(px(7.0));
            rule.set_margin_bottom(px(15.0));
        }
        for table_wrap in self.embedded_tables.borrow().iter() {
            table_wrap.set_margin_top(px(6.0));
            table_wrap.set_margin_bottom(px(10.0));
        }
        self.sync_embedded_widths();
    }

    fn connect_theme_listeners(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        theme::on_change(move || {
            let Some(page) = weak.upgrade() else {
                return false;
            };
            page.apply_theme_tags();
            true
        });

        let weak = Rc::downgrade(self);
        theme::on_appearance(move || {
            let Some(page) = weak.upgrade() else {
                return false;
            };
            page.apply_theme_tags();
            true
        });
    }

    fn connect_resize_sync(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.scroller
            .hadjustment()
            .connect_page_size_notify(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.sync_embedded_widths();
                }
            });
    }

    fn sync_embedded_widths(&self) {
        let mut page_width = self.scroller.hadjustment().page_size().round() as i32;
        if page_width <= 0 {
            page_width = self.scroller.width().max(self.view.width());
        }
        let base_margin = theme::content_px(BASE_VIEW_MARGIN);
        let width = (page_width - (base_margin * 2 + 8)).max(240);
        for rule in self.embedded_rules.borrow().iter() {
            rule.set_size_request(width, 1);
        }
        for table in self.embedded_tables.borrow().iter() {
            table.set_size_request(width, -1);
        }
    }

    fn link_at_window_coords(&self, x: f64, y: f64) -> Option<String> {
        let (bx, by) =
            self.view
                .window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let iter = self.view.iter_at_location(bx, by)?;
        let offset = iter.offset();
        self.links
            .borrow()
            .iter()
            .find(|span| offset >= span.start_offset && offset < span.end_offset)
            .map(|span| span.dest.clone())
    }

    fn connect_link_interaction(self: &Rc<Self>, on_open_link: Rc<dyn Fn(&str)>) {
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |_, x, y| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            let dest = page.link_at_window_coords(x, y);
            let is_link = dest.is_some();
            if is_link != page.hovering_link.replace(is_link) {
                if is_link {
                    let cursor = gdk::Cursor::from_name("pointer", None);
                    page.view.set_cursor(cursor.as_ref());
                } else {
                    page.view.set_cursor(None);
                }
            }
            page.view.set_tooltip_text(dest.as_deref());
        });
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(page) = weak.upgrade()
                && page.hovering_link.replace(false)
            {
                page.view.set_cursor(None);
                page.view.set_tooltip_text(None);
            }
        });
        self.view.add_controller(motion);

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let weak = Rc::downgrade(self);
        click.connect_released(move |_, n_press, x, y| {
            if n_press != 1 {
                return;
            }
            let Some(page) = weak.upgrade() else {
                return;
            };
            // Don't trigger link navigation if the user just dragged a selection.
            if page.buffer.has_selection() {
                return;
            }
            if let Some(dest) = page.link_at_window_coords(x, y) {
                on_open_link(&dest);
            }
        });
        self.view.add_controller(click);
    }

    fn connect_search_signals(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.search.entry.connect_search_changed(move |entry| {
            let Some(page) = weak.upgrade() else {
                return;
            };
            let text = entry.text();
            if text.is_empty() {
                page.search.settings.set_search_text(None);
                page.search.context.set_highlight(false);
                page.search.skip_next_incremental_select.set(false);
            } else {
                page.search.settings.set_search_text(Some(text.as_str()));
                page.search.context.set_highlight(true);
                if page.search.skip_next_incremental_select.replace(false) {
                    page.update_match_count();
                    return;
                }
                page.select_first_from_anchor();
            }
            page.update_match_count();
        });

        let weak = Rc::downgrade(self);
        self.search.entry.connect_activate(move |_| {
            if let Some(page) = weak.upgrade() {
                page.find_next();
            }
        });

        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(page) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let mods = state & gtk::accelerator_get_default_mod_mask();
            if (key == gdk::Key::Return || key == gdk::Key::KP_Enter)
                && mods == gdk::ModifierType::SHIFT_MASK
            {
                page.find_previous();
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::Escape && mods.is_empty() {
                page.close_search();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.search.entry.add_controller(keys);

        let weak = Rc::downgrade(self);
        self.search.match_case.connect_toggled(move |btn| {
            if let Some(page) = weak.upgrade() {
                page.search.settings.set_case_sensitive(btn.is_active());
                page.select_first_from_anchor();
                page.update_match_count();
            }
        });

        let weak = Rc::downgrade(self);
        self.search.whole_word.connect_toggled(move |btn| {
            if let Some(page) = weak.upgrade() {
                page.search.settings.set_at_word_boundaries(btn.is_active());
                page.select_first_from_anchor();
                page.update_match_count();
            }
        });

        let weak = Rc::downgrade(self);
        self.search
            .context
            .connect_occurrences_count_notify(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.update_match_count();
                }
            });
    }

    fn short_selection(&self) -> Option<String> {
        let (start, end) = self.buffer.selection_bounds()?;
        let text = self.buffer.text(&start, &end, false);
        let s = text.as_str();
        if s.is_empty()
            || s.contains('\n')
            || s.contains('\r')
            || s.chars().count() > MAX_PREPOPULATE_CHARS
        {
            return None;
        }
        Some(s.to_string())
    }

    fn selection_start_offset(&self) -> i32 {
        self.buffer
            .selection_bounds()
            .map(|(start, _)| start.offset())
            .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()).offset())
    }

    fn select_first_from_anchor(&self) {
        if self.search.settings.search_text().is_none() {
            return;
        }
        let anchor = self.buffer.iter_at_offset(self.search.anchor_offset.get());
        if let Some((start, end, _)) = self.search.context.forward(&anchor) {
            self.select_and_scroll(&start, &end);
        }
    }

    fn step_search(&self, forward: bool) -> bool {
        if self.search.settings.search_text().is_none() {
            let query = self.search.entry.text();
            if query.is_empty() {
                return false;
            }
            self.search.settings.set_search_text(Some(query.as_str()));
        }
        let found = if forward {
            let start = self
                .buffer
                .selection_bounds()
                .map(|(_, end)| end)
                .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()));
            self.search.context.forward(&start)
        } else {
            let start = self
                .buffer
                .selection_bounds()
                .map(|(start, _)| start)
                .unwrap_or_else(|| self.buffer.iter_at_mark(&self.buffer.get_insert()));
            self.search.context.backward(&start)
        };
        if let Some((start, end, _)) = found {
            self.select_and_scroll(&start, &end);
            self.update_match_count();
            true
        } else {
            self.update_match_count();
            false
        }
    }

    fn select_and_scroll(&self, start: &gtk::TextIter, end: &gtk::TextIter) {
        self.buffer.select_range(start, end);
        let mut target = *start;
        self.view
            .scroll_to_iter(&mut target, 0.15, false, 0.0, 0.35);
    }

    fn update_match_count(&self) {
        let query = self.search.entry.text();
        if query.is_empty() {
            self.search.match_count.set_visible(false);
            self.search.entry.remove_css_class(NO_MATCH_CLASS);
            return;
        }
        let total = self.search.context.occurrences_count();
        if total < 0 {
            self.search.match_count.set_visible(false);
            self.search.entry.remove_css_class(NO_MATCH_CLASS);
            return;
        }
        self.search.match_count.set_visible(true);
        if total == 0 {
            self.search.match_count.set_text("No matches");
            self.search.entry.add_css_class(NO_MATCH_CLASS);
            return;
        }
        self.search.entry.remove_css_class(NO_MATCH_CLASS);
        let current = self
            .buffer
            .selection_bounds()
            .map(|(s, e)| self.search.context.occurrence_position(&s, &e))
            .unwrap_or(-1);
        let text = if current > 0 {
            format!(
                "{} of {}",
                format_thousands(current as usize),
                format_thousands(total as usize)
            )
        } else {
            format!(
                "{} {}",
                format_thousands(total as usize),
                if total == 1 { "match" } else { "matches" }
            )
        };
        self.search.match_count.set_text(&text);
    }
}

fn build_search(buffer: &sourceview5::Buffer) -> PreviewSearch {
    let settings = sourceview5::SearchSettings::new();
    settings.set_wrap_around(true);
    settings.set_regex_enabled(false);
    settings.set_case_sensitive(false);
    settings.set_at_word_boundaries(false);

    let context = sourceview5::SearchContext::new(buffer, Some(&settings));
    context.set_highlight(false);

    let entry = gtk::SearchEntry::new();
    entry.set_placeholder_text(Some("Find in preview"));
    entry.set_hexpand(true);

    let match_count = gtk::Label::new(None);
    match_count.add_css_class("dim-label");
    match_count.add_css_class("search-match-count");
    match_count.set_visible(false);

    let nav_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    nav_box.add_css_class("linked");
    let prev_button = gtk::Button::from_icon_name("go-up-symbolic");
    prev_button.set_tooltip_text(Some("Previous Match (Shift+Enter / Shift+F3)"));
    prev_button.set_action_name(Some("win.find-previous"));
    let next_button = gtk::Button::from_icon_name("go-down-symbolic");
    next_button.set_tooltip_text(Some("Next Match (Enter / F3)"));
    next_button.set_action_name(Some("win.find-next"));
    nav_box.append(&prev_button);
    nav_box.append(&next_button);

    let options_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    options_box.add_css_class("linked");
    let match_case = gtk::ToggleButton::with_label("Aa");
    match_case.set_tooltip_text(Some("Match Case"));
    let whole_word = gtk::ToggleButton::with_label("W");
    whole_word.set_tooltip_text(Some("Whole Word"));
    options_box.append(&match_case);
    options_box.append(&whole_word);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.append(&entry);
    row.append(&match_count);
    row.append(&nav_box);
    row.append(&options_box);

    let bar = gtk::SearchBar::new();
    bar.set_child(Some(&row));
    bar.connect_entry(&entry);
    bar.set_show_close_button(true);

    PreviewSearch {
        bar,
        entry,
        match_count,
        match_case,
        whole_word,
        context,
        settings,
        anchor_offset: Cell::new(0),
        skip_next_incremental_select: Cell::new(false),
    }
}

fn install_tags(buffer: &sourceview5::Buffer) {
    let table = buffer.tag_table();

    let heading_specs = [
        (TAG_H1, 1.80, 14, 10),
        (TAG_H2, 1.42, 12, 8),
        (TAG_H3, 1.20, 12, 6),
        (TAG_H4, 1.08, 10, 4),
        (TAG_H5, 1.00, 8, 4),
        (TAG_H6, 0.95, 8, 4),
    ];
    for (name, scale, above, below) in heading_specs {
        let tag = gtk::TextTag::new(Some(name));
        tag.set_scale(scale);
        tag.set_weight(pango::Weight::Bold.into_glib());
        tag.set_pixels_above_lines(above);
        tag.set_pixels_below_lines(below);
        table.add(&tag);
    }

    let paragraph = gtk::TextTag::new(Some(TAG_PARAGRAPH));
    paragraph.set_pixels_above_lines(4);
    paragraph.set_pixels_below_lines(12);
    table.add(&paragraph);

    let strong = gtk::TextTag::new(Some(TAG_STRONG));
    strong.set_weight(pango::Weight::Bold.into_glib());
    table.add(&strong);

    let emphasis = gtk::TextTag::new(Some(TAG_EMPHASIS));
    emphasis.set_style(pango::Style::Italic);
    table.add(&emphasis);

    let strike = gtk::TextTag::new(Some(TAG_STRIKETHROUGH));
    strike.set_strikethrough(true);
    table.add(&strike);

    let inline_code = gtk::TextTag::new(Some(TAG_INLINE_CODE));
    inline_code.set_scale(0.92);
    table.add(&inline_code);

    let code_block = gtk::TextTag::new(Some(TAG_CODE_BLOCK));
    code_block.set_scale(0.90);
    table.add(&code_block);

    let code_info = gtk::TextTag::new(Some(TAG_CODE_INFO));
    code_info.set_scale(0.80);
    table.add(&code_info);

    let blockquote = gtk::TextTag::new(Some(TAG_BLOCKQUOTE));
    blockquote.set_style(pango::Style::Italic);
    table.add(&blockquote);

    let link = gtk::TextTag::new(Some(TAG_LINK));
    link.set_underline(pango::Underline::Single);
    table.add(&link);

    let list_marker = gtk::TextTag::new(Some(TAG_LIST_MARKER));
    list_marker.set_weight(pango::Weight::Bold.into_glib());
    table.add(&list_marker);

    for depth in 1..=6 {
        let tag_name = list_depth_tag(depth);
        let tag = gtk::TextTag::new(Some(&tag_name));
        table.add(&tag);
    }

    let rule = gtk::TextTag::new(Some(TAG_RULE));
    rule.set_pixels_above_lines(6);
    rule.set_pixels_below_lines(6);
    table.add(&rule);

    // Added after list/code tags so its higher priority overrides trailing spacing
    // on the final line of a top-level list or code block.
    let block_end = gtk::TextTag::new(Some(TAG_BLOCK_END));
    block_end.set_pixels_below_lines(12);
    table.add(&block_end);
}

fn list_depth_tag(depth: usize) -> String {
    format!("md-list-{}", depth.clamp(1, 6))
}

fn heading_tag(level: u8) -> &'static str {
    match level {
        1 => TAG_H1,
        2 => TAG_H2,
        3 => TAG_H3,
        4 => TAG_H4,
        5 => TAG_H5,
        _ => TAG_H6,
    }
}

fn blend(a: gdk::RGBA, b: gdk::RGBA, t: f32) -> gdk::RGBA {
    gdk::RGBA::new(
        a.red() + (b.red() - a.red()) * t,
        a.green() + (b.green() - a.green()) * t,
        a.blue() + (b.blue() - a.blue()) * t,
        1.0,
    )
}

struct BufferRenderer<'a> {
    view: &'a sourceview5::View,
    buffer: &'a sourceview5::Buffer,
    links: &'a mut Vec<LinkSpan>,
    rules: &'a mut Vec<gtk::Separator>,
    tables: &'a mut Vec<gtk::Box>,
    has_content: bool,
    quote_depth: usize,
    list_depth: usize,
}

impl<'a> BufferRenderer<'a> {
    fn ensure_block_break(&mut self) {
        if self.has_content {
            let mut end = self.buffer.end_iter();
            self.buffer.insert(&mut end, "\n");
        }
        self.has_content = true;
    }

    fn render_blocks(&mut self, blocks: &[Block]) {
        for block in blocks {
            self.render_block(block);
        }
    }

    fn render_block(&mut self, block: &Block) {
        match block {
            Block::Heading { level, inlines } => {
                self.ensure_block_break();
                let start_offset = self.buffer.end_iter().offset();
                self.render_inlines(inlines, &[]);
                self.apply_tag_name_range(heading_tag(*level), start_offset);
            }
            Block::Paragraph { inlines } => {
                self.ensure_block_break();
                let start_offset = self.buffer.end_iter().offset();
                if self.quote_depth > 0 {
                    let prefix = "│ ".repeat(self.quote_depth);
                    self.insert_text(&prefix, &[TAG_BLOCKQUOTE]);
                }
                self.render_inlines(inlines, &[]);
                if self.quote_depth > 0 {
                    self.apply_tag_name_range(TAG_BLOCKQUOTE, start_offset);
                } else if self.list_depth > 0 {
                    let tag = list_depth_tag(self.list_depth);
                    self.apply_tag_name_range(&tag, start_offset);
                } else {
                    self.apply_tag_name_range(TAG_PARAGRAPH, start_offset);
                }
            }
            Block::Quote { blocks } => {
                self.quote_depth += 1;
                self.render_blocks(blocks);
                self.quote_depth -= 1;
            }
            Block::Code { info, code } => {
                self.ensure_block_break();
                if let Some(info) = info {
                    let start_offset = self.buffer.end_iter().offset();
                    self.insert_text(info, &[TAG_CODE_INFO]);
                    self.apply_tag_name_range(TAG_CODE_INFO, start_offset);
                    let mut end = self.buffer.end_iter();
                    self.buffer.insert(&mut end, "\n");
                }
                let start_offset = self.buffer.end_iter().offset();
                self.insert_text(code, &[TAG_CODE_BLOCK]);
                self.apply_tag_name_range(TAG_CODE_BLOCK, start_offset);
                if self.list_depth == 0 {
                    self.apply_trailing_block_spacing();
                }
            }
            Block::List {
                ordered_start,
                items,
            } => {
                self.list_depth += 1;
                for (index, item) in items.iter().enumerate() {
                    self.render_list_item(*ordered_start, index, item);
                }
                self.list_depth -= 1;
                if self.list_depth == 0 {
                    self.apply_trailing_block_spacing();
                }
            }
            Block::Table {
                alignments,
                headers,
                rows,
            } => {
                self.ensure_block_break();
                self.embed_table(alignments, headers, rows);
            }
            Block::Rule => {
                self.ensure_block_break();
                self.embed_rule();
            }
        }
    }

    fn render_list_item(&mut self, ordered_start: Option<u64>, index: usize, item: &ListItem) {
        let marker = if let Some(checked) = item.task {
            if checked {
                "☑ ".to_string()
            } else {
                "☐ ".to_string()
            }
        } else if let Some(start) = ordered_start {
            format!("{}. ", start + index as u64)
        } else {
            match self.list_depth {
                1 => "• ".to_string(),
                2 => "◦ ".to_string(),
                _ => "▪ ".to_string(),
            }
        };

        let mut first = true;
        for block in &item.blocks {
            if first && let Block::Paragraph { inlines } = block {
                first = false;
                self.ensure_block_break();
                let start_offset = self.buffer.end_iter().offset();
                if self.quote_depth > 0 {
                    let prefix = "│ ".repeat(self.quote_depth);
                    self.insert_text(&prefix, &[TAG_BLOCKQUOTE]);
                }
                self.insert_text(&marker, &[TAG_LIST_MARKER]);
                self.render_inlines(inlines, &[]);
                let tag = list_depth_tag(self.list_depth);
                self.apply_tag_name_range(&tag, start_offset);
                if self.quote_depth > 0 {
                    self.apply_tag_name_range(TAG_BLOCKQUOTE, start_offset);
                }
            } else {
                if first {
                    first = false;
                    self.ensure_block_break();
                    let start_offset = self.buffer.end_iter().offset();
                    self.insert_text(&marker, &[TAG_LIST_MARKER]);
                    let tag = list_depth_tag(self.list_depth);
                    self.apply_tag_name_range(&tag, start_offset);
                }
                self.render_block(block);
            }
        }
    }

    fn render_inlines(&mut self, inlines: &[Inline], active_tags: &[&str]) {
        for inline in inlines {
            match inline {
                Inline::Text(text) => self.insert_text(text, active_tags),
                Inline::Code(code) => {
                    let mut tags = active_tags.to_vec();
                    tags.push(TAG_INLINE_CODE);
                    self.insert_text(&format!(" {code} "), &tags);
                }
                Inline::SoftBreak => self.insert_text(" ", active_tags),
                Inline::HardBreak => self.insert_text("\n", active_tags),
                Inline::Styled { style, children } => {
                    let mut tags = active_tags.to_vec();
                    tags.push(match style {
                        InlineStyle::Strong => TAG_STRONG,
                        InlineStyle::Emphasis => TAG_EMPHASIS,
                        InlineStyle::Strikethrough => TAG_STRIKETHROUGH,
                    });
                    self.render_inlines(children, &tags);
                }
                Inline::Link { dest, children } => {
                    let start_offset = self.buffer.end_iter().offset();
                    let mut tags = active_tags.to_vec();
                    tags.push(TAG_LINK);
                    self.render_inlines(children, &tags);
                    let end_offset = self.buffer.end_iter().offset();
                    if end_offset > start_offset && !dest.is_empty() {
                        self.links.push(LinkSpan {
                            start_offset,
                            end_offset,
                            dest: dest.clone(),
                        });
                    }
                }
                Inline::Image { alt, .. } => {
                    let label = if alt.is_empty() {
                        "[image]".to_string()
                    } else {
                        format!("[{alt}]")
                    };
                    self.insert_text(&label, active_tags);
                }
            }
        }
    }

    fn insert_text(&mut self, text: &str, tag_names: &[&str]) {
        if text.is_empty() {
            return;
        }
        let start_offset = self.buffer.end_iter().offset();
        let mut end = self.buffer.end_iter();
        self.buffer.insert(&mut end, text);
        for name in tag_names {
            self.apply_tag_name_range(name, start_offset);
        }
    }

    fn apply_tag_name_range(&self, name: &str, start_offset: i32) {
        let start = self.buffer.iter_at_offset(start_offset);
        let end = self.buffer.end_iter();
        self.buffer.apply_tag_by_name(name, &start, &end);
    }

    fn apply_trailing_block_spacing(&self) {
        let end = self.buffer.end_iter();
        let mut line_start = end;
        line_start.set_line_offset(0);
        if end.offset() > line_start.offset() {
            self.buffer
                .apply_tag_by_name(TAG_BLOCK_END, &line_start, &end);
        }
    }

    fn embed_rule(&mut self) {
        let start_offset = self.buffer.end_iter().offset();
        let mut end = self.buffer.end_iter();
        let anchor = self.buffer.create_child_anchor(&mut end);
        self.apply_tag_name_range(TAG_RULE, start_offset);
        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        sep.add_css_class("based-md-rule");
        sep.set_margin_top(theme::content_px(7.0));
        sep.set_margin_bottom(theme::content_px(15.0));
        self.view.add_child_at_anchor(&sep, &anchor);
        self.rules.push(sep);
    }

    fn embed_table(
        &mut self,
        alignments: &[Alignment],
        headers: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
    ) {
        let grid = gtk::Grid::new();
        grid.add_css_class("based-md-table");
        grid.set_row_spacing(0);
        grid.set_column_spacing(0);
        grid.set_hexpand(true);
        grid.set_column_homogeneous(false);

        let col_count = headers
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));

        if !headers.is_empty() {
            let is_last_row = rows.is_empty();
            for col in 0..col_count {
                let cell_inlines = headers.get(col).map(Vec::as_slice).unwrap_or(&[]);
                let align = alignments.get(col).copied().unwrap_or(Alignment::None);
                let is_last_col = col + 1 == col_count;
                let cell =
                    build_table_cell(cell_inlines, align, true, false, is_last_col, is_last_row);
                grid.attach(&cell, col as i32, 0, 1, 1);
            }
        }

        let row_offset = i32::from(!headers.is_empty());
        for (row_idx, row) in rows.iter().enumerate() {
            let alt = row_idx % 2 == 1;
            let is_last_row = row_idx + 1 == rows.len();
            for col in 0..col_count {
                let cell_inlines = row.get(col).map(Vec::as_slice).unwrap_or(&[]);
                let align = alignments.get(col).copied().unwrap_or(Alignment::None);
                let is_last_col = col + 1 == col_count;
                let cell =
                    build_table_cell(cell_inlines, align, false, alt, is_last_col, is_last_row);
                grid.attach(&cell, col as i32, row_idx as i32 + row_offset, 1, 1);
            }
        }

        let wrap = gtk::Box::new(gtk::Orientation::Vertical, 0);
        wrap.add_css_class("based-md-table-wrap");
        wrap.set_overflow(gtk::Overflow::Hidden);
        wrap.set_hexpand(true);
        wrap.set_margin_top(theme::content_px(6.0));
        wrap.set_margin_bottom(theme::content_px(10.0));
        wrap.append(&grid);

        let mut end = self.buffer.end_iter();
        let anchor = self.buffer.create_child_anchor(&mut end);
        self.view.add_child_at_anchor(&wrap, &anchor);
        self.tables.push(wrap);
    }
}

fn build_table_cell(
    inlines: &[Inline],
    align: Alignment,
    is_header: bool,
    is_alt_row: bool,
    is_last_col: bool,
    is_last_row: bool,
) -> gtk::Box {
    let markup = inlines_to_pango_markup(inlines);
    let label = gtk::Label::new(None);
    label.set_markup(&markup);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_selectable(true);
    label.set_hexpand(true);

    let xalign = match align {
        Alignment::Center => 0.5,
        Alignment::Right => 1.0,
        Alignment::Left | Alignment::None => 0.0,
    };
    label.set_xalign(xalign);
    label.set_halign(gtk::Align::Fill);

    let cell = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    cell.set_hexpand(true);
    cell.add_css_class("based-md-table-cell");
    if is_header {
        cell.add_css_class("based-md-table-header");
    } else if is_alt_row {
        cell.add_css_class("based-md-table-row-alt");
    }
    if is_last_col {
        cell.add_css_class("based-md-table-last-col");
    }
    if is_last_row {
        cell.add_css_class("based-md-table-last-row");
    }
    cell.append(&label);
    cell
}

fn inlines_to_pango_markup(inlines: &[Inline]) -> String {
    let mut out = String::new();
    append_pango_markup(inlines, &mut out);
    out
}

fn append_pango_markup(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(text) => out.push_str(&glib::markup_escape_text(text)),
            Inline::Code(code) => {
                out.push_str("<tt>");
                out.push_str(&glib::markup_escape_text(code));
                out.push_str("</tt>");
            }
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
            Inline::Styled { style, children } => {
                let (open, close) = match style {
                    InlineStyle::Strong => ("<b>", "</b>"),
                    InlineStyle::Emphasis => ("<i>", "</i>"),
                    InlineStyle::Strikethrough => ("<s>", "</s>"),
                };
                out.push_str(open);
                append_pango_markup(children, out);
                out.push_str(close);
            }
            Inline::Link { children, .. } => {
                out.push_str("<u>");
                append_pango_markup(children, out);
                out.push_str("</u>");
            }
            Inline::Image { alt, .. } => {
                let label = if alt.is_empty() { "[image]" } else { alt };
                out.push_str(&glib::markup_escape_text(label));
            }
        }
    }
}
