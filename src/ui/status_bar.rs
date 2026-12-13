//! The status bar shown under the editor and under each diff pane.
//!
//! Presentation only: the numbers come from `core::textstats`.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::core::textstats::{CursorPosition, LineEnding, SelectionStats, TextStats};

const ENCODING_LABEL: &str = "UTF-8";
pub(super) const READ_ONLY_WARNING_CLASS: &str = "based-read-only-warning";
/// Marker set on the warning popover when an outside press on the mode
/// field dismisses it, so the field's release handler does not reopen
/// the popover for the same click (see `dismiss_read_only_warning_on_outside_click`).
pub(super) const WARNING_CLICK_CLOSE_CLASS: &str = "based-warning-click-close";
/// CSS class on the **Read Only** row while permanently locked: the row is
/// an inert label (sensitive but unfocusable, click-guarded, and without
/// hover highlighting, so it keeps normal colours instead of dimming).
pub(super) const READ_ONLY_LOCKED_CLASS: &str = "based-read-only-locked";
/// CSS class on the mode field while its base state is insensitive
/// (while a command runs): keeps the field dimmed even during the
/// warning's temporary re-sensitization (see `warn_read_only`).
pub(super) const MODE_DIMMED_CLASS: &str = "based-mode-dimmed";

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
    /// The popover's `MODE` header label (only in the headed model form).
    header: gtk::Label,
    /// The unwrapped row model, reused to rebuild the headed/plain forms.
    model: gio::Menu,
    /// Whether the popover currently uses the headed model form.
    headed: Cell<bool>,
    read_only_row: gtk::Button,
    /// The **Read Only** toggle row's checkmark, shown while read-only.
    read_only_check: gtk::Image,
    /// The **Read Only** row's accelerator hint, hidden while locked (the
    /// shortcut cannot apply there).
    read_only_accel: gtk::Label,
    markdown_row: gtk::Button,
    /// The **Markdown Preview** toggle row's checkmark, shown in preview.
    markdown_check: gtk::Image,
    /// Whether this tab is currently showing Markdown Preview.
    markdown_active: Cell<bool>,
    /// Whether this tab may show Markdown Preview (see
    /// `DocumentTab::markdown_eligible`).
    markdown_eligible: Cell<bool>,
    /// Whether Read Only is permanently locked (process-output and
    /// reference tabs).
    locked_read_only: Cell<bool>,
}

impl ModeMenu {
    /// Whether the mode field itself should be sensitive: locked tabs
    /// keep it sensitive only while Markdown Preview can be offered
    /// (while a command runs there is nothing to offer, so the field is
    /// dimmed; `warn_read_only` temporarily re-sensitizes it so the
    /// warning subtree is not dimmed by ancestor insensitivity).
    fn field_sensitive(&self) -> bool {
        !self.locked_read_only.get() || self.markdown_eligible.get()
    }

    /// Show the **Markdown Preview** row only when eligible and the
    /// read-only warning is not showing, and the **Read Only** row unless
    /// Markdown Preview is active — except that a permanently locked row
    /// is an inert label, so the headed popover omits it whenever the
    /// **Markdown Preview** row is there to show; it appears in the
    /// warning form (and as the sole row on tabs without preview). The
    /// inert row remains sensitive (so it is not dimmed) but is
    /// unfocusable, carries the locked CSS class (no hover highlight,
    /// default cursor), has its click guarded in `set_mode_menu`, is
    /// outlined by the warning form, and has no `Alt+R` hint, which cannot
    /// apply there.
    fn apply_row_visibility(&self) {
        let warning = self.popover.has_css_class(READ_ONLY_WARNING_CLASS);
        let locked = self.locked_read_only.get();
        let markdown_visible = self.markdown_eligible.get() && !warning;
        self.read_only_row
            .set_visible(!self.markdown_active.get() && (!locked || warning || !markdown_visible));
        self.read_only_row.set_focusable(!locked);
        self.read_only_row
            .set_cursor_from_name(locked.then_some("default"));
        if locked {
            self.read_only_row.add_css_class(READ_ONLY_LOCKED_CLASS);
        } else {
            self.read_only_row.remove_css_class(READ_ONLY_LOCKED_CLASS);
        }
        self.read_only_accel.set_visible(!locked);
        self.markdown_row.set_visible(markdown_visible);
    }

    /// Switch between the headed model form (header section above the
    /// rows) and the plain form (rows only, used by the read-only
    /// warning), rebuilding the model and re-adding the custom children.
    /// Callers invoke this while the popover is not visible.
    fn set_headed(&self, headed: bool) {
        if self.headed.get() == headed {
            self.apply_row_visibility();
            return;
        }
        if self.headed.get() {
            self.popover.remove_child(&self.header);
        }
        self.popover.remove_child(&self.read_only_row);
        self.popover.remove_child(&self.markdown_row);
        if headed {
            self.popover
                .set_menu_model(Some(&crate::ui::wrap_menu_with_header(&self.model)));
            self.popover
                .add_child(&self.header, crate::ui::POPOVER_MENU_HEADER_ID);
        } else {
            self.popover.set_menu_model(Some(&self.model));
        }
        self.popover
            .add_child(&self.read_only_row, crate::ui::MODE_READ_ONLY_ID);
        self.popover
            .add_child(&self.markdown_row, crate::ui::MODE_MARKDOWN_ID);
        self.headed.set(headed);
        self.apply_row_visibility();
    }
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
        popover.add_css_class("based-trim-popover");
        popover.set_parent(&label);
        popover.set_autohide(false);
        popover.set_can_focus(false);
        crate::ui::suppress_tooltip_while_popover_open(&label, &popover);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        list.set_margin_top(6);
        list.set_margin_bottom(6);
        list.set_margin_start(6);
        list.set_margin_end(6);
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

/// Compact inline process controls placed directly to the left of the
/// **Run command or script** gear icon on strictly read-only command output tabs.
pub(crate) struct ProcessStatusControls {
    root: gtk::Box,
    pub(crate) clear_button: gtk::Button,
    pub(crate) rerun_button: gtk::Button,
    pub(crate) stop_button: gtk::Button,
}

impl ProcessStatusControls {
    fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.set_valign(gtk::Align::Center);
        root.set_visible(false);

        let clear_button = Self::action_button("Clear", false);
        let rerun_button = Self::action_button("Rerun", false);
        let stop_button = Self::action_button("Stop", true);

        root.append(&clear_button);
        root.append(&separator());
        root.append(&rerun_button);
        root.append(&stop_button);

        Self {
            root,
            clear_button,
            rerun_button,
            stop_button,
        }
    }

    fn action_button(label: &str, destructive: bool) -> gtk::Button {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("flat");
        btn.add_css_class("status-bar-button");
        btn.add_css_class("caption");
        if destructive {
            btn.add_css_class("destructive-action");
        }
        btn.set_focus_on_click(false);
        btn.set_valign(gtk::Align::Center);
        btn.set_cursor_from_name(Some("pointer"));
        btn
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
    scripts_separator: Option<gtk::Separator>,
    /// Editor bar only: yellow ▲ and whitespace indicator group + its trailing
    /// separator (hidden on process output tabs).
    indicators_box: Option<gtk::Box>,
    indicators_separator: Option<gtk::Separator>,
    baseline_diff: Option<gtk::Label>,
    baseline_diff_spacer: Option<gtk::Label>,
    whitespace: Option<WhitespaceIndicator>,
    /// Editor bar only: inline Clear / Rerun / Stop buttons grouped with
    /// `scripts_button` on process output tabs.
    process_controls: Option<ProcessStatusControls>,
    process_scripts_separator: Option<gtk::Separator>,
    alt_held: Cell<bool>,
    read_only: Cell<bool>,
    ending: gtk::Label,
    ending_menu: OnceCell<gtk::PopoverMenu>,
    ending_model: OnceCell<gio::Menu>,
    /// Editor bar only.
    mode: Option<gtk::Label>,
    mode_menu: OnceCell<Rc<ModeMenu>>,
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
            scripts_separator,
            indicators_box,
            indicators_separator,
            baseline_diff,
            baseline_diff_spacer,
            whitespace,
            process_controls,
            process_scripts_separator,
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

            let indicators_sep = separator();
            root.append(&indicators);
            root.append(&indicators_sep);

            let run_group = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            run_group.set_valign(gtk::Align::Center);

            let process_controls = ProcessStatusControls::new();
            run_group.append(&process_controls.root);

            let proc_scripts_sep = separator();
            proc_scripts_sep.set_visible(false);
            run_group.append(&proc_scripts_sep);

            let scripts_btn = gtk::Button::from_icon_name("emblem-system-symbolic");
            scripts_btn.add_css_class("flat");
            scripts_btn.add_css_class("status-bar-button");
            scripts_btn.set_focus_on_click(false);
            scripts_btn.set_valign(gtk::Align::Center);
            scripts_btn.set_cursor_from_name(Some("pointer"));
            scripts_btn.set_tooltip_text(Some("Run command or script"));
            scripts_btn.set_visible(false);
            run_group.append(&scripts_btn);

            root.append(&run_group);

            let scripts_sep = separator();
            scripts_sep.set_visible(false);
            root.append(&scripts_sep);

            (
                Some(scripts_btn),
                Some(scripts_sep),
                Some(indicators),
                Some(indicators_sep),
                Some(diff),
                Some(diff_spacer),
                Some(whitespace),
                Some(process_controls),
                Some(proc_scripts_sep),
            )
        } else {
            (None, None, None, None, None, None, None, None, None)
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
            scripts_separator,
            indicators_box,
            indicators_separator,
            baseline_diff,
            baseline_diff_spacer,
            whitespace,
            process_controls,
            process_scripts_separator,
            alt_held: Cell::new(false),
            read_only: Cell::new(false),
            ending,
            ending_menu: OnceCell::new(),
            ending_model: OnceCell::new(),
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
        self.sync_ending_controls();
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
        self.sync_run_group_separator();
    }

    fn sync_run_group_separator(&self) {
        let scripts_visible = self
            .scripts_button
            .as_ref()
            .is_some_and(|btn| btn.is_visible());
        let process_visible = self
            .process_controls
            .as_ref()
            .is_some_and(|c| c.root.is_visible());
        if let Some(sep) = &self.process_scripts_separator {
            sep.set_visible(scripts_visible && process_visible);
        }
        if let Some(sep) = &self.scripts_separator {
            sep.set_visible(scripts_visible || process_visible);
        }
    }

    /// Switch the pinned-scripts status bar button between the gear icon and an
    /// animated spinner while one or more pinned scripts are running.
    pub fn set_pinned_scripts_running(&self, running: bool) {
        let Some(btn) = &self.scripts_button else {
            return;
        };
        if running {
            if btn.icon_name().is_some() {
                let image = gtk::Image::new();
                image.set_pixel_size(14);
                let spinner = adw::SpinnerPaintable::new(Some(&image));
                image.set_paintable(Some(&spinner));
                btn.set_child(Some(&image));
            }
            if btn.tooltip_text().is_some() {
                btn.set_tooltip_text(Some("Running…"));
            }
        } else {
            if btn.icon_name().is_none() {
                btn.set_icon_name("emblem-system-symbolic");
            }
            if btn.tooltip_text().is_some() {
                btn.set_tooltip_text(Some("Run command or script"));
            }
        }
    }

    /// Return the pinned-scripts button on an editor status bar, if present.
    pub fn scripts_button(&self) -> Option<&gtk::Button> {
        self.scripts_button.as_ref()
    }

    /// Return the inline process controls on an editor status bar, if present.
    pub(crate) fn process_controls(&self) -> Option<&ProcessStatusControls> {
        self.process_controls.as_ref()
    }

    /// Show or hide the inline process controls grouped to the left of the
    /// **Run command or script** button, hiding the whitespace indicator on
    /// process tabs.
    pub(crate) fn set_process_controls(&self, visible: bool, running: bool) {
        if let Some(controls) = &self.process_controls {
            controls.root.set_visible(visible);
            controls.stop_button.set_visible(running);
            controls.stop_button.set_sensitive(running);
            controls.rerun_button.set_visible(!running);
            controls.rerun_button.set_sensitive(!running);
        }
        if let Some(ws) = &self.whitespace
            && visible
            && ws.popover.get_visible()
        {
            ws.popover.popdown();
        }
        if let Some(box_) = &self.indicators_box {
            box_.set_visible(!visible);
        }
        if let Some(sep) = &self.indicators_separator {
            sep.set_visible(!visible);
        }
        self.sync_run_group_separator();
    }

    pub(crate) fn set_process_stop_sensitive(&self, sensitive: bool) {
        if let Some(controls) = &self.process_controls {
            controls.stop_button.set_sensitive(sensitive);
        }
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

    /// Show INS, OVR or RO (no-op on a pane bar). Disables and dims the EOL
    /// Conversion field while read-only or when there are no line breaks.
    pub fn set_mode(&self, mode: EditMode) {
        let read_only = mode == EditMode::ReadOnly;
        self.read_only.set(read_only);
        if !read_only {
            self.dismiss_read_only_warning();
        }
        if let Some(label) = &self.mode {
            label.set_text(mode.label());
        }
        if let Some(menu) = self.mode_menu.get() {
            menu.read_only_check
                .set_opacity(if read_only { 1.0 } else { 0.0 });
        }
        self.sync_ending_controls();
    }

    fn sync_ending_controls(&self) {
        let Some(ending_popover) = self.ending_menu.get() else {
            return;
        };
        let stats = self.last_stats.get();
        let has_breaks = stats.is_some_and(|s| s.lines > 1);
        let interactive = !self.read_only.get() && has_breaks;
        if let Some(model) = self.ending_model.get() {
            model.remove_all();
            if has_breaks && let Some(stats) = stats {
                match stats.line_ending {
                    LineEnding::Lf => {
                        model.append(Some("Windows (CRLF)"), Some("win.convert-eol-crlf"));
                    }
                    LineEnding::CrLf => {
                        model.append(Some("Unix (LF)"), Some("win.convert-eol-lf"));
                    }
                    LineEnding::Mixed => {
                        model.append(Some("Windows (CRLF)"), Some("win.convert-eol-crlf"));
                        model.append(Some("Unix (LF)"), Some("win.convert-eol-lf"));
                    }
                }
            }
        }
        if !interactive && ending_popover.is_visible() {
            ending_popover.popdown();
        }
        self.ending.set_sensitive(interactive);
        self.ending
            .set_cursor_from_name(interactive.then_some("pointer"));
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
        let popover = Self::attach_menu(
            &self.ending,
            model,
            "Convert line endings",
            Some("EOL Conversion"),
        );
        assert!(self.ending_menu.set(popover).is_ok());
        assert!(self.ending_model.set(model.clone()).is_ok());
        self.sync_ending_controls();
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

    /// Make the INS/OVR/RO field clickable (no-op on a pane bar). The
    /// headed **MODE** popover's items are custom toggle rows with
    /// trailing checkmarks and accelerator hints, like **Word Wrap** in
    /// the main menu: **Read Only** (`Alt+R`, toggling `win.read-only`)
    /// above **Markdown Preview** (`Alt+P`, toggling
    /// `win.markdown-preview`). Row visibility follows the tab's Markdown
    /// state (see `set_markdown_preview`) and the read-only warning.
    pub fn set_mode_menu(&self, model: &gio::Menu) {
        if let Some(label) = &self.mode {
            let (popover, header) = crate::ui::headed_popover_menu_with_header(model, "Mode");
            let (read_only_row, read_only_check, read_only_accel) =
                crate::ui::build_menu_toggle_row("Read Only", "Alt+R", false);
            popover.add_child(&read_only_row, crate::ui::MODE_READ_ONLY_ID);
            let (markdown_row, markdown_check, _markdown_accel) =
                crate::ui::build_menu_toggle_row("Markdown Preview", "Alt+P", false);
            popover.add_child(&markdown_row, crate::ui::MODE_MARKDOWN_ID);
            for (row, action) in [
                (&read_only_row, "win.read-only"),
                (&markdown_row, "win.markdown-preview"),
            ] {
                let popover_weak = popover.downgrade();
                row.connect_clicked(move |button| {
                    // A locked **Read Only** row is an inert label: it
                    // stays sensitive so it is not dimmed, but clicks do
                    // nothing (no popdown, no action).
                    if button.has_css_class(READ_ONLY_LOCKED_CLASS) {
                        return;
                    }
                    if let Some(popover) = popover_weak.upgrade() {
                        popover.popdown();
                    }
                    let _ = button.activate_action(action, None);
                });
            }
            Self::finish_attach(label, &popover, "Mode");
            let timer = Rc::new(WarningTimer::default());
            let menu = Rc::new(ModeMenu {
                popover: popover.clone(),
                timer: timer.clone(),
                header,
                model: model.clone(),
                headed: Cell::new(true),
                read_only_row,
                read_only_check,
                read_only_accel,
                markdown_row,
                markdown_check,
                markdown_active: Cell::new(false),
                markdown_eligible: Cell::new(false),
                locked_read_only: Cell::new(false),
            });
            menu.apply_row_visibility();
            {
                let menu_for_close = menu.clone();
                let timer_for_close = timer.clone();
                let label_for_close = label.clone();
                popover.connect_closed(move |popover| {
                    timer_for_close.cancel();
                    popover.remove_css_class(READ_ONLY_WARNING_CLASS);
                    menu_for_close.set_headed(true);
                    // Restore the field's base sensitivity (the warning
                    // may have temporarily sensitized a dimmed field).
                    sync_mode_field_label(&label_for_close, menu_for_close.field_sensitive());
                });
            }
            let weak = popover.downgrade();
            label.connect_unmap(move |_| {
                if let Some(popover) = weak.upgrade()
                    && popover.has_css_class(READ_ONLY_WARNING_CLASS)
                {
                    popover.popdown();
                }
            });
            assert!(self.mode_menu.set(menu).is_ok());
        }
    }

    /// Sync the mode popover's Markdown Preview row (and the Read Only
    /// row's visibility) to this tab's preview state. No-op on a pane bar
    /// or before `set_mode_menu`.
    pub(super) fn set_markdown_preview(&self, active: bool, eligible: bool) {
        let Some(menu) = self.mode_menu.get() else {
            return;
        };
        menu.markdown_active.set(active);
        menu.markdown_eligible.set(eligible);
        menu.markdown_check
            .set_opacity(if active { 1.0 } else { 0.0 });
        menu.apply_row_visibility();
    }

    /// Lock or unlock Read Only in the status bar (process-output and
    /// reference tabs cannot be taken out of read-only mode). The mode
    /// field is sensitive only when there is something to offer
    /// (unlocked, or Markdown Preview eligible); while a command runs
    /// it is dimmed and insensitive. `warn_read_only` temporarily
    /// re-sensitizes it while the warning is up, because an insensitive
    /// ancestor would dim the whole popover subtree.
    pub(super) fn set_locked_read_only(&self, locked: bool) {
        let sensitive = if let Some(menu) = self.mode_menu.get() {
            menu.locked_read_only.set(locked);
            menu.apply_row_visibility();
            menu.field_sensitive()
        } else {
            !locked
        };
        if let Some(mode) = &self.mode {
            sync_mode_field_label(mode, sensitive);
        }
    }

    /// Briefly show the mode menu without making it modal or claiming
    /// focus. The warning form drops the **MODE** header and the
    /// **Markdown Preview** row (the `connect_closed` handler in
    /// `set_mode_menu` restores the headed form), so the popup only
    /// signals the read-only state.
    pub fn warn_read_only(&self) {
        let Some(menu) = self.mode_menu.get() else {
            return;
        };
        let popover = &menu.popover;
        let timer = &menu.timer;
        if !self.root.is_mapped() {
            return;
        }
        if popover.is_visible() {
            // Do not replace a menu the user explicitly opened.
            if !popover.has_css_class(READ_ONLY_WARNING_CLASS) {
                return;
            }
        } else {
            // An insensitive mode field (dimmed while a command runs)
            // would dim this popover's whole subtree; sensitize it for
            // the warning's duration (its `based-mode-dimmed` class
            // stays on, so the field itself remains dimmed). The
            // `connect_closed` handler in `set_mode_menu` restores the
            // base sensitivity on close.
            if let Some(mode) = &self.mode {
                mode.set_sensitive(true);
                mode.set_cursor_from_name(Some("pointer"));
            }
            popover.set_autohide(false);
            popover.set_can_focus(false);
            popover.add_css_class(READ_ONLY_WARNING_CLASS);
            menu.set_headed(false);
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

    /// Dismiss the read-only warning on a press anywhere outside it
    /// (the window-level capture gesture in `window/status.rs`, the
    /// same one that dismisses the whitespace popover). The press
    /// itself still reaches its target (editor cursor placement, tab
    /// switch, button): this only pops the warning down. A press on
    /// the mode field marks the popover so the field's release handler
    /// treats the click as a plain dismiss instead of reopening.
    pub(super) fn dismiss_read_only_warning_on_outside_click(
        &self,
        gesture: &gtk::GestureClick,
        x: f64,
        y: f64,
    ) {
        let Some(menu) = self.mode_menu.get() else {
            return;
        };
        // Clear a marker left by a press whose release never landed on
        // the mode field; the release handler clears it on its path.
        menu.popover.remove_css_class(WARNING_CLICK_CLOSE_CLASS);
        if !menu.popover.is_visible() || !menu.popover.has_css_class(READ_ONLY_WARNING_CLASS) {
            return;
        }
        let Some(window) = gesture.widget() else {
            return;
        };
        let inside_bounds = menu.popover.compute_bounds(&window).is_some_and(|bounds| {
            x >= f64::from(bounds.x())
                && x < f64::from(bounds.x() + bounds.width())
                && y >= f64::from(bounds.y())
                && y < f64::from(bounds.y() + bounds.height())
        });
        if inside_bounds {
            return;
        }
        let surface = gesture.current_event().and_then(|event| event.surface());
        let target = window.pick(x, y, gtk::PickFlags::DEFAULT);
        if surface.is_some_and(|surface| menu.popover.surface() == Some(surface))
            || target
                .as_ref()
                .is_some_and(|widget| widget.is_ancestor(&menu.popover))
        {
            return;
        }
        let on_mode_field = self.mode.as_ref().is_some_and(|mode| {
            target
                .as_ref()
                .is_some_and(|widget| widget == mode.upcast_ref::<gtk::Widget>())
        });
        if on_mode_field {
            menu.popover.add_css_class(WARNING_CLICK_CLOSE_CLASS);
        }
        menu.popover.popdown();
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

    fn attach_menu(
        label: &gtk::Label,
        model: &gio::Menu,
        tooltip: &str,
        header: Option<&str>,
    ) -> gtk::PopoverMenu {
        let popover = match header {
            Some(title) => crate::ui::headed_popover_menu(model, title),
            None => gtk::PopoverMenu::from_model(Some(model)),
        };
        Self::finish_attach(label, &popover, tooltip);
        popover
    }

    /// Parent a status-bar menu popover to its field label and wire the
    /// click-to-open gesture, tooltip suppression, keyboard navigation,
    /// and cleanup on label destroy.
    fn finish_attach(label: &gtk::Label, popover: &gtk::PopoverMenu, tooltip: &str) {
        popover.set_parent(label);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::End);
        crate::ui::install_popover_menu_navigation(popover, Some("based-status-menu-keys"));

        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        {
            let popover = popover.clone();
            click.connect_released(move |_, _, _, _| {
                // Clicking the field while the read-only warning is
                // showing simply dismisses it; a second click opens the
                // normal popover. (Reopening immediately in the same
                // handler races the warning form's teardown and sizes
                // the headed popover wrongly.) The marker class covers
                // the outside-press path, which already dismissed the
                // warning on press (see
                // `dismiss_read_only_warning_on_outside_click`).
                if popover.has_css_class(WARNING_CLICK_CLOSE_CLASS) {
                    popover.remove_css_class(WARNING_CLICK_CLOSE_CLASS);
                    return;
                }
                if popover.has_css_class(READ_ONLY_WARNING_CLASS) {
                    popover.popdown();
                    return;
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
        crate::ui::suppress_tooltip_while_popover_open(label, popover);

        // A parented popover must be unparented before its parent goes away.
        let weak = popover.downgrade();
        label.connect_destroy(move |_| {
            if let Some(popover) = weak.upgrade() {
                popover.unparent();
            }
        });
    }
}

/// Apply a mode field's base sensitivity: actual sensitivity, cursor,
/// and the dimmed CSS class (which tracks base, not actual, sensitivity
/// so the field stays dimmed through the warning's temporary
/// re-sensitization in `warn_read_only`).
fn sync_mode_field_label(label: &gtk::Label, sensitive: bool) {
    label.set_sensitive(sensitive);
    label.set_cursor_from_name(sensitive.then_some("pointer"));
    if sensitive {
        label.remove_css_class(MODE_DIMMED_CLASS);
    } else {
        label.add_css_class(MODE_DIMMED_CLASS);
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
