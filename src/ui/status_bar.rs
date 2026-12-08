//! The status bar shown under the editor and under each diff pane.
//!
//! Presentation only: the numbers come from `core::textstats`.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::textstats::{CursorPosition, SelectionStats, TextStats};

const ENCODING_LABEL: &str = "UTF-8";
pub(super) const READ_ONLY_WARNING_CLASS: &str = "based-read-only-warning";

#[derive(Default)]
struct WarningTimer(RefCell<Option<glib::SourceId>>);

impl WarningTimer {
    fn cancel(&self) {
        if let Some(source) = self.0.take() {
            source.remove();
        }
    }
}

struct ModeMenu {
    popover: gtk::PopoverMenu,
    timer: Rc<WarningTimer>,
}

impl Drop for ModeMenu {
    fn drop(&mut self) {
        self.timer.cancel();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WhitespaceFind {
    MixedIndentation,
    MixedWhitespace,
    Blank,
    Trailing,
}

impl WhitespaceFind {
    const PRIORITY: [Self; 4] = [
        Self::MixedIndentation,
        Self::MixedWhitespace,
        Self::Blank,
        Self::Trailing,
    ];

    fn present(self, stats: TextStats) -> bool {
        match self {
            Self::MixedIndentation => stats.has_mixed_indentation,
            Self::MixedWhitespace => stats.has_mixed_whitespace,
            Self::Blank => stats.has_non_empty_blank_line,
            Self::Trailing => stats.has_trailing_whitespace,
        }
    }

    fn details(self) -> (&'static str, &'static str, &'static str, &'static str) {
        match self {
            Self::MixedIndentation => (
                "◪",
                "trailing-blank",
                "Find mixed indentation",
                "win.find-next-mixed-indentation",
            ),
            Self::MixedWhitespace => (
                "◪",
                "trailing-dirty",
                "Find mixed whitespace",
                "win.find-next-mixed-whitespace",
            ),
            Self::Blank => (
                "■",
                "trailing-blank",
                "Find non-empty blank line",
                "win.find-next-non-empty-blank-line",
            ),
            Self::Trailing => (
                "■",
                "trailing-dirty",
                "Find trailing whitespace",
                "win.find-next-trailing-whitespace",
            ),
        }
    }
}

struct WhitespaceIndicator {
    label: gtk::Label,
    popover: gtk::Popover,
    rows: [gtk::Button; 4],
    current: Rc<Cell<Option<WhitespaceFind>>>,
    available: Rc<Cell<usize>>,
    opened_by_right_click: Rc<Cell<bool>>,
}

impl WhitespaceIndicator {
    fn new() -> Self {
        let label = field("■");
        label.add_css_class("trailing-dot");
        label.add_css_class("trailing-clean");
        label.set_tooltip_text(Some("No whitespace issues"));

        let popover = gtk::Popover::new();
        popover.set_parent(&label);
        popover.set_autohide(false);
        popover.set_can_focus(false);
        crate::ui::suppress_tooltip_while_popover_open(&label, &popover);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        popover.set_child(Some(&list));
        let glyph_width = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let rows = WhitespaceFind::PRIORITY.map(|find| {
            let (glyph, color, title, action) = find.details();
            let symbol = gtk::Label::new(Some(glyph));
            symbol.add_css_class("whitespace-find-glyph");
            symbol.add_css_class(color);
            glyph_width.add_widget(&symbol);
            let text = gtk::Label::new(Some(title));
            text.set_xalign(0.0);
            text.set_hexpand(true);
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            content.append(&symbol);
            content.append(&text);

            let row = gtk::Button::new();
            row.add_css_class("flat");
            row.add_css_class("whitespace-find-row");
            row.set_child(Some(&content));
            row.set_focus_on_click(false);
            row.set_action_name(Some(action));
            row.update_property(&[gtk::accessible::Property::Label(title)]);
            list.append(&row);
            row
        });
        let current = Rc::new(Cell::new(None::<WhitespaceFind>));
        let available = Rc::new(Cell::new(0));
        let opened_by_right_click = Rc::new(Cell::new(false));
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        let active = current.clone();
        let weak = popover.downgrade();
        click.connect_released(move |gesture, _, _, _| {
            if weak.upgrade().is_some_and(|menu| menu.get_visible()) {
                return;
            }
            if let (Some(label), Some(find)) = (gesture.widget(), active.get()) {
                let _ = label.activate_action(find.details().3, None);
            }
        });
        label.add_controller(click);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        let weak = popover.downgrade();
        let count = available.clone();
        let pinned = opened_by_right_click.clone();
        right_click.connect_released(move |gesture, _, _, _| {
            if count.get() >= 2
                && let Some(popover) = weak.upgrade()
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                if pinned.replace(true) {
                    pinned.set(false);
                    popover.popdown();
                } else {
                    popover.popup();
                }
            }
        });
        label.add_controller(right_click);
        let weak_label = label.downgrade();
        let pinned = opened_by_right_click.clone();
        popover.connect_visible_notify(move |popover| {
            let open = popover.get_visible();
            if !open {
                pinned.set(false);
            }
            if let Some(label) = weak_label.upgrade() {
                label.set_has_tooltip(!open);
                if open {
                    label.trigger_tooltip_query();
                }
            }
        });
        let weak = popover.downgrade();
        label.connect_unmap(move |_| {
            if let Some(popover) = weak.upgrade() {
                popover.popdown();
            }
        });
        let weak = popover.downgrade();
        label.connect_destroy(move |_| {
            if let Some(popover) = weak.upgrade() {
                popover.unparent();
            }
        });
        Self {
            label,
            popover,
            rows,
            current,
            available,
            opened_by_right_click,
        }
    }

    fn refresh(&self, stats: Option<TextStats>, alt: bool) {
        let applicable =
            WhitespaceFind::PRIORITY.map(|find| stats.is_some_and(|stats| find.present(stats)));
        let count = applicable.into_iter().filter(|&present| present).count();
        self.available.set(count);
        for (row, present) in self.rows.iter().zip(applicable) {
            row.set_visible(present);
        }
        let mut finds = WhitespaceFind::PRIORITY
            .into_iter()
            .zip(applicable)
            .filter_map(|(find, available)| available.then_some(find));
        let primary = finds.next();
        let secondary = finds.next();
        let multiple_buried = count >= 3;
        let show_menu = ((alt && multiple_buried)
            || (self.opened_by_right_click.get() && count >= 2))
            && self.label.is_mapped();
        let next = if alt && !multiple_buried {
            secondary.or(primary)
        } else {
            primary
        };
        if self.current.replace(next) != next {
            let (glyph, class, title, _) = next.map_or(
                ("■", "trailing-clean", "No whitespace issues", ""),
                WhitespaceFind::details,
            );
            for old in ["trailing-clean", "trailing-dirty", "trailing-blank"] {
                self.label.remove_css_class(old);
            }
            self.label.add_css_class(class);
            self.label.set_text(glyph);
            self.label.set_tooltip_text(Some(title));
            self.label.set_has_tooltip(!self.popover.get_visible());
            self.label.set_cursor_from_name(next.map(|_| "pointer"));
        }
        if show_menu {
            if !self.popover.get_visible() {
                self.popover.popup();
            }
        } else if self.popover.get_visible() {
            self.popover.popdown();
        }
    }
}

/// What the right-most field of the editor bar shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditMode {
    Insert,
    Overwrite,
    /// The document is read-only.
    ReadOnly,
}

impl EditMode {
    fn label(self) -> &'static str {
        match self {
            EditMode::Insert => "INS",
            EditMode::Overwrite => "OVR",
            EditMode::ReadOnly => "RO",
        }
    }
}

pub struct StatusBar {
    pub root: gtk::Box,
    stats: gtk::Label,
    /// The last measurement applied to the widgets, so cursor and selection
    /// moves that leave the text unchanged do not repeat label or dot updates.
    last_stats: Cell<Option<TextStats>>,
    /// Editor bar only.
    cursor: Option<gtk::Label>,
    /// Editor bar only: hidden until the first edit.
    last_edit_separator: Option<gtk::Separator>,
    last_edit: Option<gtk::Label>,
    /// Editor bar only: clickable script icon shown only when at least one
    /// script-preset pair is pinned (or running), opening the pinned scripts
    /// popover. Swaps to an animated spinner while a pinned script is running.
    scripts_button: Option<gtk::Button>,
    scripts_stack: Option<gtk::Stack>,
    scripts_spinner: Option<gtk::Spinner>,
    scripts_separator: Option<gtk::Separator>,
    /// Editor bar only: yellow ▲ shown only when the document has a baseline
    /// that differs from its live content, clickable to enter Diff Mode.
    baseline_diff: Option<gtk::Label>,
    baseline_diff_spacer: Option<gtk::Label>,
    whitespace: Option<WhitespaceIndicator>,
    alt_held: Cell<bool>,
    ending: gtk::Label,
    ending_menu: OnceCell<gtk::PopoverMenu>,
    /// Editor bar only.
    mode: Option<gtk::Label>,
    mode_menu: OnceCell<ModeMenu>,
}

impl StatusBar {
    /// Full bar for the editor:
    /// `bytes chars lines | Ln Col Pos | last edit ... | [▲ ]■ | line ending | UTF-8 | INS`.
    pub fn editor() -> Self {
        Self::build(true)
    }

    /// Reduced bar for a read-only diff pane:
    /// `bytes chars lines ... line ending | UTF-8`.
    pub fn pane() -> Self {
        Self::build(false)
    }

    fn build(editor: bool) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.add_css_class("status-bar");

        let stats = field("");
        root.append(&stats);

        let (cursor, last_edit_separator, last_edit) = if editor {
            root.append(&separator());
            let label = field("");
            root.append(&label);
            let last_edit_separator = separator();
            last_edit_separator.set_visible(false);
            root.append(&last_edit_separator);
            let last_edit = field("");
            last_edit.set_visible(false);
            root.append(&last_edit);
            (Some(label), Some(last_edit_separator), Some(last_edit))
        } else {
            (None, None, None)
        };

        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        root.append(&spacer);

        let (
            scripts_button,
            scripts_stack,
            scripts_spinner,
            scripts_separator,
            baseline_diff,
            baseline_diff_spacer,
            whitespace,
        ) = if editor {
            let indicators = gtk::Box::new(gtk::Orientation::Horizontal, 0);

            let diff = field("▲");
            diff.add_css_class("baseline-diff");
            diff.set_tooltip_text(Some("Compare with baseline"));
            diff.set_cursor_from_name(Some("pointer"));
            diff.set_visible(false);
            indicators.append(&diff);

            let diff_spacer = field(" ");
            diff_spacer.set_visible(false);
            indicators.append(&diff_spacer);

            let whitespace = WhitespaceIndicator::new();
            indicators.append(&whitespace.label);

            root.append(&indicators);
            root.append(&separator());

            let scripts_icon = gtk::Image::from_icon_name("emblem-system-symbolic");
            let scripts_spinner = gtk::Spinner::new();
            let scripts_stack = gtk::Stack::new();
            scripts_stack.set_hhomogeneous(true);
            scripts_stack.set_vhomogeneous(true);
            scripts_stack.add_named(&scripts_icon, Some("icon"));
            scripts_stack.add_named(&scripts_spinner, Some("spinner"));
            scripts_stack.set_visible_child_name("icon");

            let scripts_btn = gtk::Button::new();
            scripts_btn.set_child(Some(&scripts_stack));
            scripts_btn.add_css_class("flat");
            scripts_btn.add_css_class("status-bar-button");
            scripts_btn.set_focus_on_click(false);
            scripts_btn.set_cursor_from_name(Some("pointer"));
            scripts_btn.set_tooltip_text(Some("Run script"));
            scripts_btn.set_visible(false);
            root.append(&scripts_btn);

            let scripts_sep = separator();
            scripts_sep.set_visible(false);
            root.append(&scripts_sep);

            (
                Some(scripts_btn),
                Some(scripts_stack),
                Some(scripts_spinner),
                Some(scripts_sep),
                Some(diff),
                Some(diff_spacer),
                Some(whitespace),
            )
        } else {
            (None, None, None, None, None, None, None)
        };

        let ending = field("");
        root.append(&ending);
        root.append(&separator());
        root.append(&field(ENCODING_LABEL));

        let mode = if editor {
            root.append(&separator());
            let label = field(EditMode::Insert.label());
            root.append(&label);
            Some(label)
        } else {
            None
        };

        Self {
            root,
            stats,
            last_stats: Cell::new(None),
            cursor,
            last_edit_separator,
            last_edit,
            scripts_button,
            scripts_stack,
            scripts_spinner,
            scripts_separator,
            baseline_diff,
            baseline_diff_spacer,
            whitespace,
            alt_held: Cell::new(false),
            ending,
            ending_menu: OnceCell::new(),
            mode,
            mode_menu: OnceCell::new(),
        }
    }

    /// Update byte and character counts, line count and line-ending style.
    /// A measurement identical to the one already displayed is ignored, so
    /// cursor and selection refreshes do not re-format labels or restyle the
    /// whitespace dot.
    pub fn set_stats(&self, stats: &TextStats) {
        if self.last_stats.get() == Some(*stats) {
            return;
        }
        self.last_stats.set(Some(*stats));
        self.stats.set_text(&stats.summary());
        self.ending.set_text(stats.line_ending.label());
        if let Some(indicator) = &self.whitespace {
            indicator.refresh(Some(*stats), self.alt_held.get());
        }
    }

    /// Reveal lower-priority whitespace actions while Alt is held.
    pub fn set_alt_held(&self, held: bool) {
        if self.alt_held.replace(held) != held
            && let Some(indicator) = &self.whitespace
        {
            indicator.refresh(self.last_stats.get(), held);
        }
    }

    pub(super) fn dismiss_whitespace_popover(&self) -> bool {
        if let Some(indicator) = &self.whitespace
            && indicator.popover.get_visible()
        {
            indicator.popover.popdown();
            return true;
        }
        false
    }

    pub(super) fn dismiss_whitespace_popover_on_outside_click(
        &self,
        gesture: &gtk::GestureClick,
        x: f64,
        y: f64,
    ) {
        let Some(indicator) = self
            .whitespace
            .as_ref()
            .filter(|indicator| indicator.opened_by_right_click.get())
        else {
            return;
        };
        let surface = gesture.current_event().and_then(|event| event.surface());
        let target = gesture
            .widget()
            .and_then(|widget| widget.pick(x, y, gtk::PickFlags::DEFAULT));
        if !surface.is_some_and(|surface| indicator.popover.surface() == Some(surface))
            && !target.is_some_and(|widget| {
                &widget == indicator.label.upcast_ref::<gtk::Widget>()
                    || widget.is_ancestor(&indicator.popover)
            })
        {
            indicator.popover.popdown();
        }
    }

    /// Show or hide the pinned-scripts button in the editor status bar.
    pub fn set_pinned_scripts_visible(&self, visible: bool) {
        if let Some(btn) = &self.scripts_button {
            btn.set_visible(visible);
        }
        if let Some(sep) = &self.scripts_separator {
            sep.set_visible(visible);
        }
    }

    /// Switch the pinned-scripts status bar button between the gear icon and an
    /// animated spinner while one or more pinned scripts are running.
    pub fn set_pinned_scripts_running(&self, running: bool) {
        if let (Some(stack), Some(spinner), Some(btn)) = (
            &self.scripts_stack,
            &self.scripts_spinner,
            &self.scripts_button,
        ) {
            if running {
                spinner.start();
                stack.set_visible_child_name("spinner");
                if btn.tooltip_text().is_some() {
                    btn.set_tooltip_text(Some("Script running"));
                }
            } else {
                spinner.stop();
                stack.set_visible_child_name("icon");
                if btn.tooltip_text().is_some() {
                    btn.set_tooltip_text(Some("Run script"));
                }
            }
        }
    }

    /// Return the pinned-scripts button on an editor status bar, if present.
    pub fn scripts_button(&self) -> Option<&gtk::Button> {
        self.scripts_button.as_ref()
    }

    /// Show or hide the yellow baseline-diff triangle to the left of the
    /// whitespace indicator (no-op on a pane bar).
    pub fn set_baseline_diff(&self, differs: bool) {
        if let (Some(label), Some(spacer)) = (&self.baseline_diff, &self.baseline_diff_spacer) {
            label.set_visible(differs);
            spacer.set_visible(differs);
        }
    }

    /// Make the baseline-diff triangle activate `action` on a primary click.
    pub fn set_baseline_diff_action(&self, action: &str) {
        let Some(label) = &self.baseline_diff else {
            return;
        };
        let action = action.to_string();
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        click.connect_released(move |gesture, _, _, _| {
            let Some(widget) = gesture.widget() else {
                return;
            };
            let _ = widget.activate_action(&action, None);
        });
        label.add_controller(click);
    }

    /// The baseline-diff triangle, for the UI smoke test.
    #[cfg(test)]
    pub(crate) fn baseline_diff_label(&self) -> Option<&gtk::Label> {
        self.baseline_diff.as_ref()
    }

    /// The trailing-whitespace indicator, for the UI smoke test.
    #[cfg(test)]
    pub(crate) fn trailing_label(&self) -> Option<&gtk::Label> {
        self.whitespace.as_ref().map(|indicator| &indicator.label)
    }

    #[cfg(test)]
    pub(crate) fn whitespace_popover(&self) -> &gtk::Popover {
        &self.whitespace.as_ref().unwrap().popover
    }

    /// Update the cursor fields (no-op on a pane bar). With a selection, the
    /// `Pos` field is replaced by the selection size.
    pub fn set_cursor(&self, cursor: &CursorPosition, selection: Option<&SelectionStats>) {
        if let Some(label) = &self.cursor {
            label.set_text(&cursor.summary(selection));
        }
    }

    /// Show INS, OVR or RO (no-op on a pane bar).
    pub fn set_mode(&self, mode: EditMode) {
        if mode != EditMode::ReadOnly {
            self.dismiss_read_only_warning();
        }
        if let Some(label) = &self.mode {
            label.set_text(mode.label());
        }
    }

    /// Show the last-edit text, or hide the field for `None` (no-op on a
    /// pane bar).
    pub fn set_last_edit(&self, text: Option<&str>) {
        if let (Some(label), Some(separator)) = (&self.last_edit, &self.last_edit_separator) {
            label.set_text(text.unwrap_or(""));
            label.set_visible(text.is_some());
            separator.set_visible(text.is_some());
        }
    }

    /// Make the line-ending field clickable: a primary click pops up `model`
    /// (whose actions are resolved through the window the bar lives in).
    pub fn set_ending_menu(&self, model: &gio::Menu) {
        let popover = Self::attach_menu(&self.ending, model, "Convert line endings");
        assert!(self.ending_menu.set(popover).is_ok());
    }

    /// Return all menu popovers owned by this status bar so the window can
    /// restore keyboard focus when they close.
    pub fn popovers(&self) -> Vec<gtk::Popover> {
        let mut out = Vec::new();
        if let Some(pop) = self.ending_menu.get() {
            out.push(pop.clone().upcast());
        }
        if let Some(menu) = self.mode_menu.get() {
            out.push(menu.popover.clone().upcast());
        }
        out
    }

    /// Make the INS/OVR/RO field clickable (no-op on a pane bar).
    pub fn set_mode_menu(&self, model: &gio::Menu) {
        if let Some(label) = &self.mode {
            let popover = Self::attach_menu(label, model, "Editing mode");
            let timer = Rc::new(WarningTimer::default());
            let timer_for_close = timer.clone();
            popover.connect_closed(move |popover| {
                timer_for_close.cancel();
                popover.remove_css_class(READ_ONLY_WARNING_CLASS);
            });
            let weak = popover.downgrade();
            label.connect_unmap(move |_| {
                if let Some(popover) = weak.upgrade()
                    && popover.has_css_class(READ_ONLY_WARNING_CLASS)
                {
                    popover.popdown();
                }
            });
            assert!(self.mode_menu.set(ModeMenu { popover, timer }).is_ok());
        }
    }

    /// Briefly show the mode menu without making it modal or claiming focus.
    pub fn warn_read_only(&self) {
        let Some(ModeMenu { popover, timer }) = self.mode_menu.get() else {
            return;
        };
        if !self.root.is_mapped() {
            return;
        }
        if popover.is_visible() {
            // Do not replace a menu the user explicitly opened.
            if !popover.has_css_class(READ_ONLY_WARNING_CLASS) {
                return;
            }
        } else {
            popover.set_autohide(false);
            popover.set_can_focus(false);
            popover.add_css_class(READ_ONLY_WARNING_CLASS);
            popover.popup();
        }

        timer.cancel();
        let weak = popover.downgrade();
        let timer_for_callback = timer.clone();
        timer.0.replace(Some(glib::timeout_add_local_once(
            Duration::from_secs(2),
            move || {
                timer_for_callback.0.take();
                if let Some(popover) = weak.upgrade() {
                    popover.popdown();
                }
            },
        )));
    }

    pub fn dismiss_read_only_warning(&self) {
        if let Some(mode) = self.mode_menu.get()
            && mode.popover.has_css_class(READ_ONLY_WARNING_CLASS)
        {
            mode.popover.popdown();
        }
    }

    pub fn dismiss_mode_menu(&self) {
        if let Some(mode) = self.mode_menu.get()
            && mode.popover.is_visible()
        {
            mode.popover.popdown();
        }
    }

    #[cfg(test)]
    pub(super) fn mode_popover(&self) -> &gtk::PopoverMenu {
        &self.mode_menu.get().unwrap().popover
    }

    fn attach_menu(label: &gtk::Label, model: &gio::Menu, tooltip: &str) -> gtk::PopoverMenu {
        let popover = gtk::PopoverMenu::from_model(Some(model));
        popover.set_parent(label);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::End);
        crate::ui::install_popover_menu_navigation(&popover, Some("based-status-menu-keys"));

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        {
            let popover = popover.clone();
            click.connect_released(move |_, _, _, _| {
                if popover.has_css_class(READ_ONLY_WARNING_CLASS) {
                    popover.popdown();
                }
                if !popover.is_autohide() {
                    popover.set_can_focus(true);
                    popover.set_autohide(true);
                }
                crate::ui::popup_menu_popover(&popover, None);
            });
        }
        label.add_controller(click);
        label.set_cursor_from_name(Some("pointer"));
        label.set_tooltip_text(Some(tooltip));
        crate::ui::suppress_tooltip_while_popover_open(label, &popover);

        // A parented popover must be unparented before its parent goes away.
        let weak = popover.downgrade();
        label.connect_destroy(move |_| {
            if let Some(popover) = weak.upgrade() {
                popover.unparent();
            }
        });
        popover
    }
}

fn field(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.add_css_class("caption");
    label
}

fn separator() -> gtk::Separator {
    gtk::Separator::new(gtk::Orientation::Vertical)
}
