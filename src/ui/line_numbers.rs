//! Shared line-number gutter renderer for the editor and full Diff Mode panes.
//!
//! Uses a `sourceview5::GutterRendererText` with symmetric `xpad` scaled to the
//! content font size so the editor and Diff Mode gutters match pixel-for-pixel
//! across all font sizes and can emphasize either the cursor line or an
//! arbitrary range of review rows.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
use sourceview5::prelude::*;

use crate::ui::theme;
use crate::ui::theme_palette::Palette;

/// Opaque foreground anchor for the custom gutter renderer (`assets/based.css`).
const LINE_NUMBER_CLASS: &str = "based-diff-line-number";

#[derive(Clone)]
pub(crate) struct LineNumberStyle {
    pub(crate) normal: String,
    pub(crate) strong: String,
    pub(crate) strong_bold: bool,
}

impl LineNumberStyle {
    pub(crate) fn from_palette(palette: &Palette) -> Self {
        Self {
            normal: palette.line_number.clone(),
            strong: palette.line_number_strong.clone(),
            strong_bold: palette.line_number_strong_bold,
        }
    }
}

pub(crate) struct LineNumberRenderer {
    pub(crate) renderer: sourceview5::GutterRendererText,
    pub(crate) strong: Rc<Cell<Option<(usize, usize)>>>,
    style: Rc<RefCell<LineNumberStyle>>,
    last_digits: Cell<usize>,
}

impl LineNumberRenderer {
    pub(crate) fn install(view: &sourceview5::View, style: LineNumberStyle) -> Self {
        view.set_show_line_numbers(false);
        let renderer = sourceview5::GutterRendererText::new();
        renderer.add_css_class(LINE_NUMBER_CLASS);
        renderer.set_alignment_mode(sourceview5::GutterRendererAlignmentMode::First);
        renderer.set_xalign(1.0);
        renderer.set_yalign(0.5);
        renderer.set_xpad(theme::content_px(6.0));
        renderer.set_visible(true);

        let strong = Rc::new(Cell::new(None));
        let style = Rc::new(RefCell::new(style));
        let query_strong = strong.clone();
        let query_style = style.clone();
        renderer.connect_query_data(move |renderer, _object, line| {
            let line = line as usize;
            let is_strong = query_strong
                .get()
                .is_some_and(|(start, end)| line >= start && line < end);
            renderer.set_markup(&line_number_markup(
                line + 1,
                is_strong,
                &query_style.borrow(),
            ));
        });
        sourceview5::prelude::ViewExt::gutter(view, gtk::TextWindowType::Left).insert(&renderer, 0);

        let line_numbers = Self {
            renderer,
            strong,
            style,
            last_digits: Cell::new(0),
        };
        line_numbers.sync_width(&view.buffer());
        line_numbers
    }

    /// Install a self-updating line-number renderer on an editor view:
    /// emphasizes the cursor's current line, re-measures when digit count
    /// changes, and refreshes on theme and font changes.
    pub(crate) fn install_for_editor(
        view: &sourceview5::View,
        buffer: &sourceview5::Buffer,
    ) -> Rc<Self> {
        let style = LineNumberStyle::from_palette(&theme::current().palette);
        let ln = Rc::new(Self::install(view, style));
        ln.sync_cursor_line(buffer);

        {
            let weak = Rc::downgrade(&ln);
            buffer.connect_cursor_position_notify(move |buf| {
                if let Some(ln) = weak.upgrade() {
                    ln.sync_cursor_line(buf);
                }
            });
        }
        {
            let weak = Rc::downgrade(&ln);
            buffer.connect_changed(move |buf| {
                if let Some(ln) = weak.upgrade() {
                    ln.sync_width_if_digits_changed(buf);
                    ln.sync_cursor_line(buf);
                }
            });
        }
        {
            let weak = Rc::downgrade(&ln);
            let weak_buf = buffer.downgrade();
            theme::on_change(move || {
                let (Some(ln), Some(buf)) = (weak.upgrade(), weak_buf.upgrade()) else {
                    return false;
                };
                ln.set_style(LineNumberStyle::from_palette(&theme::current().palette));
                ln.sync_width(&buf);
                true
            });
        }
        {
            let weak = Rc::downgrade(&ln);
            let weak_view = view.downgrade();
            let weak_buf = buffer.downgrade();
            theme::on_appearance(move || {
                let (Some(ln), Some(view), Some(buf)) =
                    (weak.upgrade(), weak_view.upgrade(), weak_buf.upgrade())
                else {
                    return false;
                };
                // A CSS font change refreshes the renderer's Pango context
                // while the next frame is laid out, after that frame's tick
                // callbacks. Re-measure on the following tick (matching
                // DiffPage::refresh_after_style) so the gutter uses the new
                // font metrics immediately.
                let weak_ln = Rc::downgrade(&ln);
                let weak_buf = buf.downgrade();
                let first = Cell::new(true);
                view.add_tick_callback(move |_, _| {
                    if first.replace(false) {
                        return glib::ControlFlow::Continue;
                    }
                    if let (Some(ln), Some(buf)) = (weak_ln.upgrade(), weak_buf.upgrade()) {
                        ln.sync_width(&buf);
                    }
                    glib::ControlFlow::Break
                });
                true
            });
        }
        {
            let weak = Rc::downgrade(&ln);
            let weak_buf = buffer.downgrade();
            view.connect_map(move |_| {
                if let (Some(ln), Some(buf)) = (weak.upgrade(), weak_buf.upgrade()) {
                    ln.sync_width(&buf);
                }
            });
        }

        ln
    }

    /// Emphasise display rows in the half-open range, or clear the emphasis.
    pub(crate) fn set_strong(&self, range: Option<(usize, usize)>) {
        if self.strong.replace(range) != range {
            self.renderer.queue_draw();
        }
    }

    pub(crate) fn set_style(&self, style: LineNumberStyle) {
        *self.style.borrow_mut() = style;
        self.renderer.queue_draw();
    }

    /// Keep the gutter wide enough for the largest line number. The renderer
    /// measures the line number set by the last query, so reserve the widest
    /// digit count as a minimum width instead.
    pub(crate) fn sync_width(&self, buffer: &impl IsA<gtk::TextBuffer>) {
        self.renderer.set_xpad(theme::content_px(6.0));
        let buffer = buffer.upcast_ref::<gtk::TextBuffer>();
        let digits = digit_count(buffer);
        self.last_digits.set(digits);
        let sample = "9".repeat(digits);
        let (width, _) =
            sourceview5::prelude::GutterRendererTextExt::measure(&self.renderer, &sample);
        self.renderer
            .set_size_request(width + self.renderer.xpad() * 2, -1);
    }

    fn sync_width_if_digits_changed(&self, buffer: &impl IsA<gtk::TextBuffer>) {
        let digits = digit_count(buffer.upcast_ref());
        if digits != self.last_digits.get() {
            self.sync_width(buffer);
        }
    }

    fn sync_cursor_line(&self, buffer: &impl IsA<gtk::TextBuffer>) {
        let buffer = buffer.upcast_ref::<gtk::TextBuffer>();
        let line = buffer.iter_at_mark(&buffer.get_insert()).line().max(0) as usize;
        self.set_strong(Some((line, line + 1)));
    }
}

fn digit_count(buffer: &gtk::TextBuffer) -> usize {
    buffer.line_count().max(99).to_string().len().max(2)
}

pub(crate) fn line_number_markup(number: usize, strong: bool, style: &LineNumberStyle) -> String {
    let color = if strong { &style.strong } else { &style.normal };
    if strong && style.strong_bold {
        format!(r#"<span foreground="{color}" weight="bold">{number}</span>"#)
    } else {
        format!(r#"<span foreground="{color}">{number}</span>"#)
    }
}
