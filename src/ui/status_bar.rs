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
pub(crate) const PROCESS_LOG_ICON_NAME: &str = "based-log-symbolic";
const PROCESS_LOG_SVG: &str = include_str!("../../assets/based-log-symbolic.svg");
const PROCESS_STOP_ICON_NAME: &str = "action-unavailable-symbolic";
const PROCESS_RERUN_ICON_NAME: &str = "view-refresh-symbolic";
pub(super) const READ_ONLY_WARNING_CLASS: &str = "based-read-only-warning";
/// CSS class on the **Read Only** row while permanently locked: the row is
/// an inert label (sensitive but unfocusable, click-guarded, and without
/// hover highlighting, so it keeps normal colours instead of dimming).
pub(super) const READ_ONLY_LOCKED_CLASS: &str = "based-read-only-locked";

#[derive(Default)]
struct WarningTimer(RefCell<Option<glib::SourceId>>);

impl WarningTimer {
    fn cancel(&self) {
        if let Some(source) = self.0.take() {
            source.remove();
        }
    }
}

type PopoverHook = Rc<dyn Fn(&gtk::Popover)>;

struct ModeMenu {
    popover: gtk::PopoverMenu,
    read_only_row: gtk::Button,
    /// The **Read Only** toggle row's checkmark, shown while read-only.
    read_only_check: gtk::Image,
    /// The **Read Only** row's accelerator hint, hidden while locked (the
    /// shortcut cannot apply there).
    read_only_accel: gtk::Label,
    markdown_row: gtk::Button,
    /// The **Markdown Preview** toggle row's checkmark, shown in preview.
    markdown_check: gtk::Image,
}

impl ModeMenu {
    /// Show the **Markdown Preview** row when eligible, and the **Read
    /// Only** row unless Markdown Preview is active — except that a
    /// permanently locked row is an inert label, so the headed popover
    /// omits it whenever **Markdown Preview** is there to show.
    fn sync_state(
        &self,
        read_only: bool,
        markdown_active: bool,
        markdown_eligible: bool,
        locked: bool,
    ) {
        self.read_only_check
            .set_opacity(if read_only { 1.0 } else { 0.0 });
        self.markdown_check
            .set_opacity(if markdown_active { 1.0 } else { 0.0 });
        self.read_only_row
            .set_visible(!markdown_active && (!locked || !markdown_eligible));
        apply_locked_row_style(
            &self.read_only_row,
            &self.read_only_check,
            &self.read_only_accel,
            locked,
        );
        self.markdown_row.set_visible(markdown_eligible);
    }
}

struct EndingMenuSlot {
    label: gtk::Label,
    last_stats: Rc<Cell<Option<TextStats>>>,
    read_only: Rc<Cell<bool>>,
    build_model: Box<dyn Fn() -> gio::Menu>,
    popover: OnceCell<gtk::PopoverMenu>,
    model: OnceCell<gio::Menu>,
    on_created: OnceCell<PopoverHook>,
}

impl EndingMenuSlot {
    fn is_interactive(&self) -> bool {
        let has_breaks = self.last_stats.get().is_some_and(|s| s.lines > 1);
        !self.read_only.get() && has_breaks
    }

    fn populate_model(model: &gio::Menu, stats: Option<TextStats>) {
        model.remove_all();
        if let Some(stats) = stats
            && stats.lines > 1
        {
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

    fn sync_controls(&self) {
        let interactive = self.is_interactive();
        if let Some(model) = self.model.get() {
            Self::populate_model(model, self.last_stats.get());
        }
        if let Some(popover) = self.popover.get()
            && !interactive
            && popover.is_visible()
        {
            popover.popdown();
        }
        self.label.set_sensitive(interactive);
        self.label
            .set_cursor_from_name(interactive.then_some("pointer"));
    }

    fn ensure_popover(&self) -> &gtk::PopoverMenu {
        self.popover.get_or_init(|| {
            let model = (self.build_model)();
            Self::populate_model(&model, self.last_stats.get());
            let _ = self.model.set(model.clone());
            let popover = crate::ui::headed_popover_menu(&model, "EOL Conversion");
            StatusBar::attach_popover_widget(&self.label, &popover);
            if let Some(hook) = self.on_created.get() {
                hook(popover.upcast_ref());
            }
            popover
        })
    }
}

struct ModeMenuSlot {
    label: gtk::Label,
    read_only: Rc<Cell<bool>>,
    markdown_active: Cell<bool>,
    markdown_eligible: Cell<bool>,
    locked_read_only: Cell<bool>,
    build_model: Box<dyn Fn() -> gio::Menu>,
    menu: OnceCell<Rc<ModeMenu>>,
    read_only_warning: Rc<OnceCell<ReadOnlyWarning>>,
    on_created: OnceCell<PopoverHook>,
}

impl ModeMenuSlot {
    /// Whether the mode field itself should be sensitive: locked tabs
    /// keep it sensitive only while Markdown Preview can be offered
    /// (while a command runs there is nothing to offer, so the field is
    /// dimmed and insensitive).
    fn field_sensitive(&self) -> bool {
        !self.locked_read_only.get() || self.markdown_eligible.get()
    }

    fn sync_if_built(&self) {
        if let Some(menu) = self.menu.get() {
            menu.sync_state(
                self.read_only.get(),
                self.markdown_active.get(),
                self.markdown_eligible.get(),
                self.locked_read_only.get(),
            );
        }
    }

    fn ensure_menu(&self) -> &Rc<ModeMenu> {
        self.menu.get_or_init(|| {
            let model = (self.build_model)();
            let popover = crate::ui::headed_popover_menu(&model, "Mode");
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
            StatusBar::attach_popover_widget(&self.label, &popover);
            {
                let warning_cell = self.read_only_warning.clone();
                popover.connect_show(move |_| {
                    if let Some(warning) = warning_cell.get()
                        && warning.popover.is_visible()
                    {
                        warning.popover.popdown();
                    }
                });
            }
            if let Some(hook) = self.on_created.get() {
                hook(popover.upcast_ref());
            }
            let menu = Rc::new(ModeMenu {
                popover,
                read_only_row,
                read_only_check,
                read_only_accel,
                markdown_row,
                markdown_check,
            });
            menu.sync_state(
                self.read_only.get(),
                self.markdown_active.get(),
                self.markdown_eligible.get(),
                self.locked_read_only.get(),
            );
            menu
        })
    }
}

struct ReadOnlyWarningSlot {
    anchor: gtk::Overlay,
    mode_label: gtk::Label,
    warning: Rc<OnceCell<ReadOnlyWarning>>,
    locked: Cell<bool>,
    on_created: OnceCell<PopoverHook>,
}

impl ReadOnlyWarningSlot {
    fn ensure_warning(&self) -> &ReadOnlyWarning {
        self.warning.get_or_init(|| {
            let warning = ReadOnlyWarning::new(&self.anchor, &self.mode_label);
            warning.set_locked(self.locked.get());
            if let Some(hook) = self.on_created.get() {
                hook(&warning.popover);
            }
            warning
        })
    }
}

/// Dedicated non-modal popover shown briefly above the mode field when an
/// edit is blocked in a read-only editor. Parented to a sensitive
/// `gtk::Overlay` wrapping the mode label so an insensitive (dimmed) `RO`
/// field while a command runs never dims the warning notice, and so
/// showing the popover never expands the status bar's layout width (as a
/// `gtk::Box` parent would when measuring visible children).
struct ReadOnlyWarning {
    popover: gtk::Popover,
    timer: Rc<WarningTimer>,
    row: gtk::Button,
    check: gtk::Image,
    accel: gtk::Label,
}

impl ReadOnlyWarning {
    fn new(anchor: &gtk::Overlay, mode_label: &gtk::Label) -> Self {
        let popover = gtk::Popover::new();
        popover.add_css_class("based-trim-popover");
        popover.add_css_class(READ_ONLY_WARNING_CLASS);
        popover.set_parent(anchor);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::End);
        popover.set_autohide(false);
        popover.set_can_focus(false);
        crate::ui::suppress_tooltip_while_popover_open(mode_label, &popover);

        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.set_margin_top(6);
        container.set_margin_bottom(6);
        container.set_margin_start(6);
        container.set_margin_end(6);
        let (row, check, accel) = crate::ui::build_menu_toggle_row("Read Only", "Alt+R", true);
        let popover_weak = popover.downgrade();
        row.connect_clicked(move |button| {
            if button.has_css_class(READ_ONLY_LOCKED_CLASS) {
                return;
            }
            if let Some(popover) = popover_weak.upgrade() {
                popover.popdown();
            }
            let _ = button.activate_action("win.read-only", None);
        });
        container.append(&row);
        popover.set_child(Some(&container));

        let timer = Rc::new(WarningTimer::default());
        {
            let timer_for_close = timer.clone();
            popover.connect_closed(move |_| {
                timer_for_close.cancel();
            });
        }
        {
            let weak = popover.downgrade();
            anchor.connect_unmap(move |_| {
                if let Some(popover) = weak.upgrade()
                    && popover.is_visible()
                {
                    popover.popdown();
                }
            });
        }
        {
            let weak = popover.downgrade();
            anchor.connect_destroy(move |_| {
                if let Some(popover) = weak.upgrade() {
                    popover.unparent();
                }
            });
        }

        Self {
            popover,
            timer,
            row,
            check,
            accel,
        }
    }

    fn set_locked(&self, locked: bool) {
        apply_locked_row_style(&self.row, &self.check, &self.accel, locked);
    }
}

impl Drop for ReadOnlyWarning {
    fn drop(&mut self) {
        self.timer.cancel();
    }
}

/// Configure a **Read Only** row as either an active toggle or a
/// permanently locked inert label (sensitive so it is not dimmed, but
/// unfocusable, without hover highlight, checkmark, or `Alt+R` hint).
fn apply_locked_row_style(row: &gtk::Button, check: &gtk::Image, accel: &gtk::Label, locked: bool) {
    row.set_focusable(!locked);
    row.set_cursor_from_name(locked.then_some("default"));
    if locked {
        row.add_css_class(READ_ONLY_LOCKED_CLASS);
    } else {
        row.remove_css_class(READ_ONLY_LOCKED_CLASS);
    }
    check.set_visible(!locked);
    accel.set_visible(!locked);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WhitespaceFind {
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

struct WhitespacePopover {
    popover: gtk::Popover,
    rows: [gtk::Button; 4],
}

impl WhitespacePopover {
    fn new(
        label: &gtk::Label,
        applicable: [bool; 4],
        opened_by_right_click: &Rc<Cell<bool>>,
    ) -> Self {
        let popover = gtk::Popover::new();
        popover.add_css_class("based-trim-popover");
        crate::ui::parent_popover_to_anchor(&popover, label);
        popover.set_autohide(false);
        popover.set_can_focus(false);
        crate::ui::suppress_tooltip_while_popover_open(label, &popover);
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
        for (row, present) in rows.iter().zip(applicable) {
            row.set_visible(present);
        }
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
        Self { popover, rows }
    }
}

struct WhitespaceIndicator {
    label: gtk::Label,
    popover: Rc<OnceCell<WhitespacePopover>>,
    applicable: Rc<Cell<[bool; 4]>>,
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

        let popover: Rc<OnceCell<WhitespacePopover>> = Rc::new(OnceCell::new());
        let applicable = Rc::new(Cell::new([false; 4]));
        let current = Rc::new(Cell::new(None::<WhitespaceFind>));
        let available = Rc::new(Cell::new(0));
        let opened_by_right_click = Rc::new(Cell::new(false));
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        {
            let active = current.clone();
            let popover = popover.clone();
            click.connect_released(move |gesture, _, _, _| {
                if popover.get().is_some_and(|menu| menu.popover.get_visible()) {
                    return;
                }
                if let (Some(label), Some(find)) = (gesture.widget(), active.get()) {
                    let _ = label.activate_action(find.details().3, None);
                }
            });
        }
        label.add_controller(click);
        let right_click = gtk::GestureClick::new();
        right_click.set_button(gdk::BUTTON_SECONDARY);
        {
            let label_weak = label.downgrade();
            let popover = popover.clone();
            let applicable = applicable.clone();
            let count = available.clone();
            let pinned = opened_by_right_click.clone();
            right_click.connect_released(move |gesture, _, _, _| {
                if count.get() >= 2
                    && let Some(label) = label_weak.upgrade()
                {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    let ws = popover
                        .get_or_init(|| WhitespacePopover::new(&label, applicable.get(), &pinned));
                    if pinned.replace(true) {
                        pinned.set(false);
                        ws.popover.popdown();
                    } else {
                        ws.popover.popup();
                    }
                }
            });
        }
        label.add_controller(right_click);
        Self {
            label,
            popover,
            applicable,
            current,
            available,
            opened_by_right_click,
        }
    }

    #[cfg(test)]
    fn ensure_popover(&self) -> &gtk::Popover {
        let ws = self.popover.get_or_init(|| {
            WhitespacePopover::new(
                &self.label,
                self.applicable.get(),
                &self.opened_by_right_click,
            )
        });
        &ws.popover
    }

    fn popover_visible(&self) -> bool {
        self.popover
            .get()
            .is_some_and(|ws| ws.popover.get_visible())
    }

    fn refresh(&self, stats: Option<TextStats>, alt: bool) {
        let applicable =
            WhitespaceFind::PRIORITY.map(|find| stats.is_some_and(|stats| find.present(stats)));
        self.applicable.set(applicable);
        let count = applicable.into_iter().filter(|&present| present).count();
        self.available.set(count);
        if let Some(ws) = self.popover.get() {
            for (row, present) in ws.rows.iter().zip(applicable) {
                row.set_visible(present);
            }
            if ws.popover.get_visible() {
                crate::ui::sync_popover_pointing_to_anchor(&self.label, &ws.popover);
            }
        }
        let mut finds = WhitespaceFind::PRIORITY
            .into_iter()
            .zip(applicable)
            .filter_map(|(find, available)| available.then_some(find));
        let primary = finds.next();
        let secondary = finds.next();
        let show_menu = self.opened_by_right_click.get() && count >= 2 && self.label.is_mapped();
        let next = if alt { secondary.or(primary) } else { primary };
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
            self.label.set_has_tooltip(!self.popover_visible());
            self.label.set_cursor_from_name(next.map(|_| "pointer"));
        }
        if show_menu {
            let ws = self.popover.get_or_init(|| {
                WhitespacePopover::new(&self.label, applicable, &self.opened_by_right_click)
            });
            if !ws.popover.get_visible() {
                ws.popover.popup();
            }
        } else if let Some(ws) = self.popover.get()
            && ws.popover.get_visible()
        {
            ws.popover.popdown();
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

/// Visual severity tint of the inline **Log** toggle button on `output = stdout` tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ProcessLogSeverity {
    #[default]
    Normal,
    Warning,
    Error,
}

/// Transient non-focus-stealing popover shown briefly above the status bar's
/// **Log** button when a script in the active tab exits with a non-zero status.
struct ProcessLogErrorPopover {
    popover: gtk::Popover,
    label: gtk::Label,
    timer: Rc<WarningTimer>,
}

impl ProcessLogErrorPopover {
    fn new(log_button: &gtk::ToggleButton) -> Self {
        let popover = gtk::Popover::new();
        popover.add_css_class("based-trim-popover");
        popover.add_css_class("based-log-error-warning");
        popover.set_parent(log_button);
        popover.set_position(gtk::PositionType::Top);
        popover.set_has_arrow(false);
        popover.set_autohide(false);
        popover.set_can_focus(false);

        let container = gtk::Box::new(gtk::Orientation::Vertical, 0);
        container.set_margin_top(6);
        container.set_margin_bottom(6);
        container.set_margin_start(6);
        container.set_margin_end(6);

        let label = gtk::Label::new(None);
        label.set_xalign(0.5);
        let row = gtk::Button::new();
        row.add_css_class("flat");
        row.add_css_class("based-log-error-row");
        row.set_focus_on_click(false);
        row.set_cursor_from_name(Some("pointer"));
        row.set_child(Some(&label));

        let popover_weak = popover.downgrade();
        let log_btn_weak = log_button.downgrade();
        row.connect_clicked(move |_| {
            if let Some(pop) = popover_weak.upgrade() {
                pop.popdown();
            }
            if let Some(btn) = log_btn_weak.upgrade() {
                btn.set_active(true);
            }
        });

        container.append(&row);
        popover.set_child(Some(&container));

        let timer = Rc::new(WarningTimer::default());
        {
            let timer_for_close = timer.clone();
            popover.connect_closed(move |_| {
                timer_for_close.cancel();
            });
        }
        {
            let weak = popover.downgrade();
            log_button.connect_unmap(move |_| {
                if let Some(pop) = weak.upgrade()
                    && pop.is_visible()
                {
                    pop.popdown();
                }
            });
        }
        {
            let weak = popover.downgrade();
            log_button.connect_destroy(move |_| {
                if let Some(pop) = weak.upgrade() {
                    pop.unparent();
                }
            });
        }

        Self {
            popover,
            label,
            timer,
        }
    }

    fn show(&self, log_button: &gtk::ToggleButton, text: &str) {
        self.label.set_text(text);
        if !log_button.is_mapped() {
            return;
        }
        if !self.popover.is_visible() {
            self.popover.popup();
        }
        self.timer.cancel();
        let weak = self.popover.downgrade();
        let timer_for_callback = self.timer.clone();
        self.timer.0.replace(Some(glib::timeout_add_local_once(
            Duration::from_secs(2),
            move || {
                timer_for_callback.0.take();
                if let Some(pop) = weak.upgrade()
                    && pop.is_visible()
                {
                    pop.popdown();
                }
            },
        )));
    }

    fn dismiss(&self) {
        self.timer.cancel();
        if self.popover.is_visible() {
            self.popover.popdown();
        }
    }
}

impl Drop for ProcessLogErrorPopover {
    fn drop(&mut self) {
        self.timer.cancel();
    }
}

/// Compact inline process controls placed directly to the left of the
/// **Run command or script** gear icon on strictly read-only command output tabs.
pub(crate) struct ProcessStatusControls {
    root: gtk::Box,
    pub(crate) log_button: gtk::ToggleButton,
    log_error_popover: OnceCell<ProcessLogErrorPopover>,
    left_sep: gtk::Separator,
    pub(crate) rerun_button: gtk::Button,
    pub(crate) stop_button: gtk::Button,
}

impl ProcessStatusControls {
    fn new() -> Self {
        crate::ui::ensure_symbolic_icon(PROCESS_LOG_ICON_NAME, PROCESS_LOG_SVG);

        let root = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        root.set_valign(gtk::Align::Center);
        root.set_visible(false);

        let log_button = gtk::ToggleButton::new();
        log_button.set_icon_name(PROCESS_LOG_ICON_NAME);
        log_button.add_css_class("flat");
        log_button.add_css_class("status-bar-button");
        log_button.set_focus_on_click(false);
        log_button.set_valign(gtk::Align::Center);
        log_button.set_cursor_from_name(Some("pointer"));
        log_button.set_visible(false);

        let left_sep = separator();
        let rerun_button = Self::action_button(PROCESS_RERUN_ICON_NAME, false);
        rerun_button.add_css_class("based-process-rerun-button");
        let stop_button = Self::action_button(PROCESS_STOP_ICON_NAME, true);

        root.append(&log_button);
        root.append(&left_sep);
        root.append(&rerun_button);
        root.append(&stop_button);

        Self {
            root,
            log_button,
            log_error_popover: OnceCell::new(),
            left_sep,
            rerun_button,
            stop_button,
        }
    }

    fn sync_separator(&self) {
        let has_left = self.log_button.get_visible();
        let has_right = self.rerun_button.get_visible() || self.stop_button.get_visible();
        self.left_sep.set_visible(has_left && has_right);
    }

    fn show_log_error(&self, text: &str) {
        let popover = self
            .log_error_popover
            .get_or_init(|| ProcessLogErrorPopover::new(&self.log_button));
        popover.show(&self.log_button, text);
    }

    fn dismiss_log_error(&self) {
        if let Some(popover) = self.log_error_popover.get() {
            popover.dismiss();
        }
    }

    #[cfg(test)]
    pub(crate) fn log_error_popover_text(&self) -> String {
        self.log_error_popover
            .get()
            .map(|p| p.label.text().to_string())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn log_error_popover(&self) -> Option<&gtk::Popover> {
        self.log_error_popover.get().map(|p| &p.popover)
    }

    fn action_button(icon_name: &str, destructive: bool) -> gtk::Button {
        let btn = gtk::Button::from_icon_name(icon_name);
        btn.add_css_class("flat");
        btn.add_css_class("status-bar-button");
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
    last_stats: Rc<Cell<Option<TextStats>>>,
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
    /// Editor bar only: container grouping `process_controls` and
    /// `scripts_button`, hidden when neither is visible so `root`'s box
    /// spacing does not add an extra gap before the line-ending field.
    run_group: Option<gtk::Box>,
    /// Editor bar only: inline Log / Clear / Rerun / Stop buttons grouped with
    /// `scripts_button` on process output tabs.
    process_controls: Option<ProcessStatusControls>,
    process_scripts_separator: Option<gtk::Separator>,
    alt_held: Cell<bool>,
    read_only: Rc<Cell<bool>>,
    ending: gtk::Label,
    ending_menu: OnceCell<Rc<EndingMenuSlot>>,
    /// Editor bar only.
    mode: Option<gtk::Label>,
    mode_menu: OnceCell<Rc<ModeMenuSlot>>,
    read_only_warning: Option<ReadOnlyWarningSlot>,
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
            run_group,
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
            run_group.set_visible(false);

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
            scripts_btn.set_tooltip_text(Some("Run script"));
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
                Some(run_group),
                Some(process_controls),
                Some(proc_scripts_sep),
            )
        } else {
            (None, None, None, None, None, None, None, None, None, None)
        };

        let ending = field("");
        root.append(&ending);
        root.append(&separator());
        root.append(&field(ENCODING_LABEL));

        let (mode, read_only_warning) = if editor {
            root.append(&separator());
            let mode_anchor = gtk::Overlay::new();
            let label = field(EditMode::Insert.label());
            mode_anchor.set_child(Some(&label));
            root.append(&mode_anchor);
            let warning = ReadOnlyWarningSlot {
                anchor: mode_anchor,
                mode_label: label.clone(),
                warning: Rc::new(OnceCell::new()),
                locked: Cell::new(false),
                on_created: OnceCell::new(),
            };
            (Some(label), Some(warning))
        } else {
            (None, None)
        };

        Self {
            root,
            stats,
            last_stats: Rc::new(Cell::new(None)),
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
            run_group,
            process_controls,
            process_scripts_separator,
            alt_held: Cell::new(false),
            read_only: Rc::new(Cell::new(false)),
            ending,
            ending_menu: OnceCell::new(),
            mode,
            mode_menu: OnceCell::new(),
            read_only_warning,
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
            && let Some(ws) = indicator.popover.get()
            && ws.popover.get_visible()
        {
            ws.popover.popdown();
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
        let Some(ws) = indicator.popover.get() else {
            return;
        };
        let surface = gesture.current_event().and_then(|event| event.surface());
        let target = gesture
            .widget()
            .and_then(|widget| widget.pick(x, y, gtk::PickFlags::DEFAULT));
        if !surface.is_some_and(|surface| ws.popover.surface() == Some(surface))
            && !target.is_some_and(|widget| {
                &widget == indicator.label.upcast_ref::<gtk::Widget>()
                    || widget.is_ancestor(&ws.popover)
            })
        {
            ws.popover.popdown();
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
            .is_some_and(|btn| btn.get_visible());
        let process_visible = self
            .process_controls
            .as_ref()
            .is_some_and(|c| c.root.get_visible());
        let any_visible = scripts_visible || process_visible;
        if let Some(group) = &self.run_group {
            group.set_visible(any_visible);
        }
        if let Some(sep) = &self.process_scripts_separator {
            sep.set_visible(scripts_visible && process_visible);
        }
        if let Some(sep) = &self.scripts_separator {
            sep.set_visible(any_visible);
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
                btn.set_tooltip_text(Some("Run script"));
            }
        }
    }

    /// Tint the pinned-scripts gear icon or spinner yellow while unviewed
    /// background `stderr` is waiting in the Run Script popover.
    pub fn set_pinned_scripts_warning(&self, warning: bool) {
        let Some(btn) = &self.scripts_button else {
            return;
        };
        if warning {
            btn.add_css_class("based-scripts-warning");
        } else {
            btn.remove_css_class("based-scripts-warning");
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
    pub(crate) fn set_process_controls(&self, visible: bool, running: bool, can_rerun: bool) {
        if let Some(controls) = &self.process_controls {
            controls.root.set_visible(visible);
            controls.stop_button.set_visible(running);
            controls.stop_button.set_sensitive(running);
            let show_rerun = !running && can_rerun;
            controls.rerun_button.set_visible(show_rerun);
            controls.rerun_button.set_sensitive(show_rerun);
            controls.sync_separator();
        }
        if let Some(ws) = &self.whitespace
            && visible
            && let Some(pop) = ws.popover.get()
            && pop.popover.get_visible()
        {
            pop.popover.popdown();
        }
        if let Some(box_) = &self.indicators_box {
            box_.set_visible(!visible);
        }
        if let Some(sep) = &self.indicators_separator {
            sep.set_visible(!visible);
        }
        self.sync_run_group_separator();
    }

    /// Update the `Log` toggle button for an `output = stdout` tab.
    pub(crate) fn set_process_log_state(
        &self,
        visible: bool,
        active: bool,
        severity: ProcessLogSeverity,
    ) {
        if let Some(controls) = &self.process_controls {
            if !visible {
                controls.dismiss_log_error();
            }
            controls.log_button.set_visible(visible);
            if controls.log_button.is_active() != active {
                controls.log_button.set_active(active);
            }
            match severity {
                ProcessLogSeverity::Normal => {
                    controls
                        .log_button
                        .remove_css_class("based-scripts-warning");
                    controls.log_button.remove_css_class("based-scripts-error");
                }
                ProcessLogSeverity::Warning => {
                    controls.log_button.add_css_class("based-scripts-warning");
                    controls.log_button.remove_css_class("based-scripts-error");
                }
                ProcessLogSeverity::Error => {
                    controls
                        .log_button
                        .remove_css_class("based-scripts-warning");
                    controls.log_button.add_css_class("based-scripts-error");
                }
            }
            controls.sync_separator();
        }
    }

    /// Briefly show a red-outlined exit-status callout (e.g. `Exited (1)`)
    /// above the **Log** button on the active tab.
    pub(crate) fn warn_process_log_error(&self, status_text: &str) {
        if let Some(controls) = &self.process_controls {
            controls.show_log_error(status_text);
        }
    }

    /// Dismiss any visible exit-status callout above the **Log** button.
    pub(crate) fn dismiss_process_log_error(&self) {
        if let Some(controls) = &self.process_controls {
            controls.dismiss_log_error();
        }
    }

    #[cfg(test)]
    pub fn stats_text(&self) -> String {
        self.stats.text().to_string()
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
            let changed = label.get_visible() != differs;
            label.set_visible(differs);
            spacer.set_visible(differs);
            if changed
                && let Some(indicator) = &self.whitespace
                && let Some(ws) = indicator.popover.get()
                && ws.popover.get_visible()
            {
                let ws_popover = ws.popover.downgrade();
                let layout_ready = Cell::new(false);
                indicator.label.add_tick_callback(move |label, _| {
                    // The first tick runs in the UPDATE phase before GTK's
                    // LAYOUT phase allocates the toggled ▲ label; sync on the
                    // next tick once `compute_bounds` reflects the new x.
                    if !layout_ready.replace(true) {
                        return glib::ControlFlow::Continue;
                    }
                    if let Some(popover) = ws_popover.upgrade()
                        && popover.get_visible()
                    {
                        crate::ui::sync_popover_pointing_to_anchor(label, &popover);
                    }
                    glib::ControlFlow::Break
                });
            }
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
        self.whitespace.as_ref().unwrap().ensure_popover()
    }

    #[cfg(test)]
    pub(crate) fn has_any_lazy_popover(&self) -> bool {
        self.ending_menu
            .get()
            .is_some_and(|slot| slot.popover.get().is_some())
            || self
                .mode_menu
                .get()
                .is_some_and(|slot| slot.menu.get().is_some())
            || self
                .read_only_warning
                .as_ref()
                .is_some_and(|slot| slot.warning.get().is_some())
            || self
                .whitespace
                .as_ref()
                .is_some_and(|ws| ws.popover.get().is_some())
            || self
                .process_controls
                .as_ref()
                .is_some_and(|pc| pc.log_error_popover.get().is_some())
    }

    /// The whitespace find currently advertised by the indicator.
    pub(crate) fn current_whitespace_find(&self) -> Option<WhitespaceFind> {
        self.whitespace
            .as_ref()
            .and_then(|indicator| indicator.current.get())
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
        if let Some(slot) = self.mode_menu.get() {
            slot.sync_if_built();
        }
        self.sync_ending_controls();
    }

    fn sync_ending_controls(&self) {
        if let Some(slot) = self.ending_menu.get() {
            slot.sync_controls();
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

    /// Register callbacks run when a lazy status-bar menu popover or the lazy
    /// read-only warning popover is first instantiated.
    pub(super) fn set_popover_hooks(
        &self,
        on_menu_popover: impl Fn(&gtk::Popover) + 'static,
        on_read_only_warning: impl Fn(&gtk::Popover) + 'static,
    ) {
        let menu_hook: PopoverHook = Rc::new(on_menu_popover);
        if let Some(slot) = self.ending_menu.get() {
            let _ = slot.on_created.set(menu_hook.clone());
            if let Some(pop) = slot.popover.get() {
                menu_hook(pop.upcast_ref());
            }
        }
        if let Some(slot) = self.mode_menu.get() {
            let _ = slot.on_created.set(menu_hook.clone());
            if let Some(menu) = slot.menu.get() {
                menu_hook(menu.popover.upcast_ref());
            }
        }
        if let Some(slot) = &self.read_only_warning {
            let warning_hook: PopoverHook = Rc::new(on_read_only_warning);
            let _ = slot.on_created.set(warning_hook.clone());
            if let Some(warning) = slot.warning.get() {
                warning_hook(&warning.popover);
            }
        }
    }

    /// Make the line-ending field clickable: its **EOL Conversion** popover
    /// is built lazily on first click.
    pub fn enable_ending_menu(&self, build_model: impl Fn() -> gio::Menu + 'static) {
        let slot = Rc::new(EndingMenuSlot {
            label: self.ending.clone(),
            last_stats: self.last_stats.clone(),
            read_only: self.read_only.clone(),
            build_model: Box::new(build_model),
            popover: OnceCell::new(),
            model: OnceCell::new(),
            on_created: OnceCell::new(),
        });
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        {
            let slot_for_click = slot.clone();
            click.connect_released(move |_, _, _, _| {
                if !slot_for_click.is_interactive() {
                    return;
                }
                let popover = slot_for_click.ensure_popover();
                crate::ui::popup_menu_popover(popover, None);
            });
        }
        self.ending.add_controller(click);
        self.ending.set_tooltip_text(Some("Convert line endings"));
        assert!(self.ending_menu.set(slot).is_ok());
        self.sync_ending_controls();
    }

    /// Return all menu popovers owned by this status bar, initializing them if
    /// needed (used by tests to inspect the EOL and MODE popovers directly).
    #[cfg(test)]
    pub fn popovers(&self) -> Vec<gtk::Popover> {
        let mut out = Vec::new();
        if let Some(slot) = self.ending_menu.get() {
            out.push(slot.ensure_popover().clone().upcast());
        }
        if let Some(slot) = self.mode_menu.get() {
            out.push(slot.ensure_menu().popover.clone().upcast());
        }
        out
    }

    /// Make the INS/OVR/RO field clickable (no-op on a pane bar). The
    /// headed **MODE** popover is built lazily on first click with custom
    /// toggle rows for **Read Only** (`Alt+R`) and **Markdown Preview**
    /// (`Alt+P`), whose visibility follows the tab's state.
    pub fn enable_mode_menu(&self, build_model: impl Fn() -> gio::Menu + 'static) {
        let Some(label) = &self.mode else {
            return;
        };
        let warning_cell = self
            .read_only_warning
            .as_ref()
            .map(|slot| slot.warning.clone())
            .unwrap_or_else(|| Rc::new(OnceCell::new()));
        let slot = Rc::new(ModeMenuSlot {
            label: label.clone(),
            read_only: self.read_only.clone(),
            markdown_active: Cell::new(false),
            markdown_eligible: Cell::new(false),
            locked_read_only: Cell::new(false),
            build_model: Box::new(build_model),
            menu: OnceCell::new(),
            read_only_warning: warning_cell,
            on_created: OnceCell::new(),
        });
        let click = gtk::GestureClick::new();
        click.set_button(gdk::BUTTON_PRIMARY);
        {
            let slot_for_click = slot.clone();
            click.connect_released(move |_, _, _, _| {
                let menu = slot_for_click.ensure_menu();
                crate::ui::popup_menu_popover(&menu.popover, None);
            });
        }
        label.add_controller(click);
        label.set_cursor_from_name(Some("pointer"));
        label.set_tooltip_text(Some("Mode"));
        assert!(self.mode_menu.set(slot).is_ok());
    }

    /// Sync the mode popover's Markdown Preview row (and the Read Only
    /// row's visibility) to this tab's preview state. No-op on a pane bar
    /// or before `enable_mode_menu`.
    pub(super) fn set_markdown_preview(&self, active: bool, eligible: bool) {
        let Some(slot) = self.mode_menu.get() else {
            return;
        };
        slot.markdown_active.set(active);
        slot.markdown_eligible.set(eligible);
        slot.sync_if_built();
    }

    /// Lock or unlock Read Only in the status bar (process-output and
    /// reference tabs cannot be taken out of read-only mode). The mode
    /// field is sensitive only when there is something to offer
    /// (unlocked, or Markdown Preview eligible); while a command runs
    /// it is dimmed and insensitive.
    pub(super) fn set_locked_read_only(&self, locked: bool) {
        let sensitive = if let Some(slot) = self.mode_menu.get() {
            slot.locked_read_only.set(locked);
            slot.sync_if_built();
            slot.field_sensitive()
        } else {
            !locked
        };
        if let Some(slot) = &self.read_only_warning {
            slot.locked.set(locked);
            if let Some(warning) = slot.warning.get() {
                warning.set_locked(locked);
            }
        }
        if let Some(mode) = &self.mode {
            mode.set_sensitive(sensitive);
            mode.set_cursor_from_name(sensitive.then_some("pointer"));
        }
    }

    /// Briefly show the dedicated read-only warning popover without
    /// making it modal or claiming focus.
    pub fn warn_read_only(&self) {
        let Some(slot) = &self.read_only_warning else {
            return;
        };
        if !self.root.is_mapped() {
            return;
        }
        // Do not open the warning over a mode menu the user explicitly opened.
        if self
            .mode_menu
            .get()
            .and_then(|slot| slot.menu.get())
            .is_some_and(|menu| menu.popover.is_visible())
        {
            return;
        }
        let warning = slot.ensure_warning();
        if !warning.popover.is_visible() {
            warning.popover.popup();
        }

        warning.timer.cancel();
        let weak = warning.popover.downgrade();
        let timer_for_callback = warning.timer.clone();
        warning.timer.0.replace(Some(glib::timeout_add_local_once(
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
        if let Some(slot) = &self.read_only_warning
            && let Some(warning) = slot.warning.get()
            && warning.popover.is_visible()
        {
            warning.popover.popdown();
        }
    }

    pub(super) fn is_read_only_warning_visible(&self) -> bool {
        self.read_only_warning
            .as_ref()
            .and_then(|slot| slot.warning.get())
            .is_some_and(|warning| warning.popover.is_visible())
    }

    #[cfg(test)]
    pub(super) fn read_only_warning_popover(&self) -> Option<&gtk::Popover> {
        self.read_only_warning
            .as_ref()
            .map(|slot| &slot.ensure_warning().popover)
    }

    pub fn dismiss_mode_menu(&self) {
        if let Some(slot) = self.mode_menu.get()
            && let Some(mode) = slot.menu.get()
            && mode.popover.is_visible()
        {
            mode.popover.popdown();
        }
        self.dismiss_read_only_warning();
    }

    #[cfg(test)]
    pub(super) fn mode_popover(&self) -> &gtk::PopoverMenu {
        &self.mode_menu.get().unwrap().ensure_menu().popover
    }

    #[cfg(test)]
    pub(super) fn mode_label(&self) -> Option<&gtk::Label> {
        self.mode.as_ref()
    }

    #[cfg(test)]
    pub(super) fn ending_label(&self) -> &gtk::Label {
        &self.ending
    }

    /// Parent a lazily created status-bar menu popover to a layout-manager
    /// ancestor of its field label (keeping `pointing_to` synced to the label's
    /// allocation on every show) and wire tooltip suppression, keyboard
    /// navigation, and cleanup on destroy. Parenting directly to the label
    /// would skip the layout-manager pass GTK needs to re-present a
    /// multi-section menu at full natural height, so the first opening clips a
    /// section separator and gains a scrollbar.
    fn attach_popover_widget(label: &gtk::Label, popover: &gtk::PopoverMenu) {
        crate::ui::parent_popover_to_anchor(popover, label);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::End);
        crate::ui::install_popover_menu_navigation(popover, Some("based-status-menu-keys"));
        crate::ui::suppress_tooltip_while_popover_open(label, popover);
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
