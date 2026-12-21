//! Manage App shell with one shared toast overlay.

mod appearance_tab;
pub(crate) mod baselines_tab;
mod behavior_tab;
mod cleanup_dialog;
mod folder_filter_dialog;
mod font_chooser;
mod font_controls;

use adw::prelude::*;
use std::rc::Rc;

use self::appearance_tab::AppearanceTab;
use crate::core::baseline_store::BaselineStore;
use crate::core::behavior::Behavior;
use crate::core::themes;
use crate::ui::app_dialog::baselines_tab::{BaselinesTab, CurrentDocument};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Baselines,
    #[default]
    Appearance,
    Behavior,
}

impl Page {
    fn name(self) -> &'static str {
        match self {
            Self::Baselines => "baselines",
            Self::Appearance => "appearance",
            Self::Behavior => "behavior",
        }
    }

    fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("baselines") => Self::Baselines,
            Some("behavior") => Self::Behavior,
            _ => Self::Appearance,
        }
    }
}

/// Build Manage App and connect its settings pages.
#[allow(clippy::too_many_arguments)]
pub fn present(
    parent: &adw::ApplicationWindow,
    store: BaselineStore,
    target: Option<CurrentDocument>,
    persist_settings: bool,
    behavior: Behavior,
    initial_page: Page,
    on_behavior_changed: impl Fn(Behavior) -> std::io::Result<()> + 'static,
    on_edit_dictionary: impl Fn(String) + 'static,
    on_closed: impl Fn(Page) + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title("Manage App")
        .content_width(780)
        .content_height(640)
        .build();
    let toasts = adw::ToastOverlay::new();
    let stack = gtk::Stack::new();
    let baselines = BaselinesTab::new(&dialog, &toasts, store, target);
    stack.add_titled(&baselines.root, Some("baselines"), "Baselines");
    let appearance = AppearanceTab::new(
        &dialog,
        &toasts,
        persist_settings.then(themes::default_path),
        persist_settings,
    );
    stack.add_titled(&appearance.root, Some("appearance"), "Appearance");
    let behavior = behavior_tab::build(
        &dialog,
        &toasts,
        behavior,
        on_behavior_changed,
        on_edit_dictionary,
    );
    stack.add_titled(&behavior, Some("behavior"), "Behavior");
    stack.set_visible_child_name(initial_page.name());
    let baselines = Rc::new(baselines);
    if stack.visible_child_name().as_deref() == Some("baselines") {
        baselines.ensure_built();
    }
    {
        let baselines = Rc::downgrade(&baselines);
        stack.connect_visible_child_name_notify(move |stack| {
            if stack.visible_child_name().as_deref() == Some("baselines")
                && let Some(baselines) = baselines.upgrade()
            {
                baselines.ensure_built();
            }
        });
    }
    let switcher = gtk::StackSwitcher::new();
    switcher.set_stack(Some(&stack));
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&switcher));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    install_keyboard_navigation(&toolbar, &switcher, &stack, &baselines);
    toasts.set_child(Some(&toolbar));
    dialog.set_child(Some(&toasts));
    if let Some(button) = active_switcher_button(&switcher) {
        dialog.set_focus(Some(&button));
    }
    // Sole strong owner of the tab state, released with the dialog.
    let closed_stack = stack.clone();
    dialog.connect_closed(move |_| {
        let _keep_alive = &baselines;
        on_closed(Page::from_name(
            closed_stack.visible_child_name().as_deref(),
        ));
    });
    dialog.present(Some(parent));
}

fn switcher_buttons(switcher: &gtk::StackSwitcher) -> Vec<gtk::ToggleButton> {
    let mut buttons = Vec::new();
    let mut child = switcher.first_child();
    while let Some(widget) = child {
        if let Ok(button) = widget.clone().downcast::<gtk::ToggleButton>()
            && button.is_visible()
            && button.is_sensitive()
        {
            buttons.push(button);
        }
        child = widget.next_sibling();
    }
    buttons
}

fn active_switcher_button(switcher: &gtk::StackSwitcher) -> Option<gtk::ToggleButton> {
    switcher_buttons(switcher)
        .into_iter()
        .find(gtk::ToggleButton::is_active)
}

fn switch_tab_by(switcher: &gtk::StackSwitcher, delta: isize) -> bool {
    let buttons = switcher_buttons(switcher);
    let len = buttons.len();
    if len == 0 {
        return false;
    }
    let current = buttons
        .iter()
        .position(gtk::ToggleButton::is_active)
        .unwrap_or(0);
    let next = (current as isize + delta).rem_euclid(len as isize) as usize;
    let target = &buttons[next];
    target.set_active(true);
    focus_target(target.upcast_ref());
    true
}

fn find_scrolled_window(widget: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
    if let Ok(scroller) = widget.clone().downcast::<gtk::ScrolledWindow>() {
        return Some(scroller);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if current.is_visible()
            && let Some(scroller) = find_scrolled_window(&current)
        {
            return Some(scroller);
        }
        child = current.next_sibling();
    }
    None
}

fn install_keyboard_navigation(
    toolbar: &adw::ToolbarView,
    switcher: &gtk::StackSwitcher,
    stack: &gtk::Stack,
    baselines: &Rc<BaselinesTab>,
) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak_toolbar = toolbar.downgrade();
    let weak_switcher = switcher.downgrade();
    let weak_stack = stack.downgrade();
    let weak_baselines = Rc::downgrade(baselines);
    keys.connect_key_pressed(move |_, key, _, state| {
        let (Some(toolbar), Some(switcher), Some(stack)) = (
            weak_toolbar.upgrade(),
            weak_switcher.upgrade(),
            weak_stack.upgrade(),
        ) else {
            return gtk::glib::Propagation::Proceed;
        };
        let Some(focus) = toolbar.root().and_then(|root| root.focus()) else {
            return gtk::glib::Propagation::Proceed;
        };
        if stack.visible_child_name().as_deref() == Some("baselines")
            && let Some(baselines) = weak_baselines.upgrade()
            && handle_baselines_shortcut(&baselines, &focus, key, state)
                == gtk::glib::Propagation::Stop
        {
            return gtk::glib::Propagation::Stop;
        }
        handle_navigation_key(&switcher, &stack, &focus, key, state)
    });
    toolbar.add_controller(keys);
}

pub(crate) fn handle_baselines_shortcut(
    baselines: &BaselinesTab,
    focus: &gtk::Widget,
    key: gtk::gdk::Key,
    state: gtk::gdk::ModifierType,
) -> gtk::glib::Propagation {
    use gtk::gdk::{Key, ModifierType};
    use gtk::glib::Propagation;

    if focus.ancestor(gtk::Popover::static_type()).is_some() || is_text_input(focus) {
        return Propagation::Proceed;
    }
    let mods = state
        & (ModifierType::SHIFT_MASK
            | ModifierType::CONTROL_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK);
    if matches!(key, Key::a | Key::A) {
        if !baselines.contains_orphan_scope_focus(focus) {
            return Propagation::Proceed;
        }
        if mods == ModifierType::CONTROL_MASK {
            baselines.select_all_visible_orphans();
            return Propagation::Stop;
        }
        if mods == (ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK) {
            baselines.deselect_all_visible_orphans();
            return Propagation::Stop;
        }
    }
    Propagation::Proceed
}

fn is_text_input(widget: &gtk::Widget) -> bool {
    widget.is::<gtk::Editable>()
        || widget.is::<gtk::TextView>()
        || widget.ancestor(gtk::Editable::static_type()).is_some()
}

pub(crate) fn handle_navigation_key(
    switcher: &gtk::StackSwitcher,
    stack: &gtk::Stack,
    focus: &gtk::Widget,
    key: gtk::gdk::Key,
    state: gtk::gdk::ModifierType,
) -> gtk::glib::Propagation {
    use gtk::gdk::{Key, ModifierType};
    use gtk::glib::Propagation;

    if focus.ancestor(gtk::Popover::static_type()).is_some() {
        return Propagation::Proceed;
    }

    let mods = state
        & (ModifierType::SHIFT_MASK
            | ModifierType::CONTROL_MASK
            | ModifierType::ALT_MASK
            | ModifierType::SUPER_MASK);

    let is_tab = matches!(key, Key::Tab | Key::KP_Tab | Key::ISO_Left_Tab);
    let is_up = matches!(key, Key::Up | Key::KP_Up);
    let is_down = matches!(key, Key::Down | Key::KP_Down);
    let is_left = matches!(key, Key::Left | Key::KP_Left);
    let is_right = matches!(key, Key::Right | Key::KP_Right);
    let is_page_up = matches!(key, Key::Page_Up | Key::KP_Page_Up);
    let is_page_down = matches!(key, Key::Page_Down | Key::KP_Page_Down);
    let is_plus = matches!(key, Key::plus | Key::KP_Add);
    let is_minus = matches!(key, Key::minus | Key::KP_Subtract);

    if mods.contains(ModifierType::CONTROL_MASK)
        && !mods.intersects(ModifierType::ALT_MASK | ModifierType::SUPER_MASK)
    {
        if is_tab {
            let backward = key == Key::ISO_Left_Tab || mods.contains(ModifierType::SHIFT_MASK);
            switch_tab_by(switcher, if backward { -1 } else { 1 });
            return Propagation::Stop;
        }
        if !mods.contains(ModifierType::SHIFT_MASK) && (is_page_up || is_page_down) {
            switch_tab_by(switcher, if is_page_up { -1 } else { 1 });
            return Propagation::Stop;
        }
        if !mods.contains(ModifierType::SHIFT_MASK) && (is_up || is_down) {
            if let Some(page) = stack.visible_child()
                && let Some(scroller) = find_scrolled_window(&page)
            {
                let scroll_type = if is_down {
                    gtk::ScrollType::StepForward
                } else {
                    gtk::ScrollType::StepBackward
                };
                let _ = scroller.emit_by_name::<bool>("scroll-child", &[&scroll_type, &false]);
            }
            return Propagation::Stop;
        }
    }

    let blocked = ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK;
    if state.intersects(blocked) {
        return Propagation::Proceed;
    }

    if !is_tab && !(is_up || is_down || is_left || is_right || is_plus || is_minus) {
        return Propagation::Proceed;
    }
    if !is_tab && !(is_plus || is_minus) && state.contains(ModifierType::SHIFT_MASK) {
        return Propagation::Proceed;
    }

    let Some(page) = stack.visible_child() else {
        return Propagation::Proceed;
    };
    let targets = collect_page_targets(&page);

    if is_same_or_descendant(focus, switcher.upcast_ref()) {
        if is_left || is_right {
            switch_tab_by(switcher, if is_left { -1 } else { 1 });
            return Propagation::Stop;
        }
        if is_down {
            if let Some(first) = targets.first() {
                focus_target(first);
            }
            return Propagation::Stop;
        }
        if is_up {
            if let Some(last) = targets.last() {
                focus_target(last);
            }
            return Propagation::Stop;
        }
        if is_tab {
            let backward = key == Key::ISO_Left_Tab || state.contains(ModifierType::SHIFT_MASK);
            let target = if backward {
                targets.last()
            } else {
                targets.first()
            };
            if let Some(target) = target {
                focus_target(target);
            }
            return Propagation::Stop;
        }
        return Propagation::Proceed;
    }

    if !is_same_or_descendant(focus, &page) {
        return Propagation::Proceed;
    }

    let Some(flat_idx) = targets
        .iter()
        .position(|target| is_same_or_descendant(focus, target))
    else {
        return Propagation::Proceed;
    };
    let current = &targets[flat_idx];

    if is_plus || is_minus {
        return if step_spin_target(current, is_plus) {
            Propagation::Stop
        } else {
            Propagation::Proceed
        };
    }

    if is_tab {
        let backward = key == Key::ISO_Left_Tab || state.contains(ModifierType::SHIFT_MASK);
        if backward {
            if flat_idx > 0 {
                focus_target(&targets[flat_idx - 1]);
            } else if let Some(button) = active_switcher_button(switcher) {
                focus_target(button.upcast_ref());
            }
        } else if flat_idx + 1 < targets.len() {
            focus_target(&targets[flat_idx + 1]);
        } else if let Some(button) = active_switcher_button(switcher) {
            focus_target(button.upcast_ref());
        }
        return Propagation::Stop;
    }

    let rows = group_into_rows(&page, &targets);
    let Some((row_idx, col_idx)) = rows
        .iter()
        .enumerate()
        .find_map(|(r, row)| row.iter().position(|&idx| idx == flat_idx).map(|c| (r, c)))
    else {
        return Propagation::Proceed;
    };

    if is_up || is_down {
        if is_up {
            if row_idx > 0 {
                let next_idx = closest_in_row(&page, &targets, flat_idx, &rows[row_idx - 1]);
                focus_target(&targets[next_idx]);
            } else if col_idx > 0 {
                focus_target(&targets[rows[row_idx][col_idx - 1]]);
            } else if let Some(button) = active_switcher_button(switcher) {
                focus_target(button.upcast_ref());
            }
        } else if row_idx + 1 < rows.len() {
            let next_idx = closest_in_row(&page, &targets, flat_idx, &rows[row_idx + 1]);
            focus_target(&targets[next_idx]);
        } else if col_idx + 1 < rows[row_idx].len() {
            focus_target(&targets[rows[row_idx][col_idx + 1]]);
        } else if let Some(button) = active_switcher_button(switcher) {
            focus_target(button.upcast_ref());
        }
        return Propagation::Stop;
    }

    if is_left || is_right {
        if let Some(entry) = current.downcast_ref::<gtk::Entry>() {
            let at_edge = if is_left {
                entry.selection_bounds().is_none() && entry.position() <= 0
            } else {
                let len = entry.text().chars().count() as i32;
                entry.selection_bounds().is_none() && entry.position() >= len
            };
            if !at_edge {
                return Propagation::Proceed;
            }
        } else if consumes_horizontal_arrows(current) {
            return Propagation::Proceed;
        }
        let row = &rows[row_idx];
        if row.len() > 1 {
            let next_col = if is_left {
                (col_idx + row.len() - 1) % row.len()
            } else {
                (col_idx + 1) % row.len()
            };
            focus_adjacent(&targets[row[next_col]], is_left);
        }
        return Propagation::Stop;
    }

    Propagation::Proceed
}

fn is_same_or_descendant(widget: &gtk::Widget, ancestor: &gtk::Widget) -> bool {
    widget == ancestor || widget.is_ancestor(ancestor)
}

fn focus_target(widget: &gtk::Widget) {
    if let Some(window) = widget
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
    {
        window.set_focus_visible(true);
    }
    if let Some(entry) = widget.downcast_ref::<gtk::Entry>()
        && entry.grab_focus_without_selecting()
    {
        return;
    }
    if !widget.grab_focus() {
        let _ = widget.child_focus(gtk::DirectionType::TabForward);
    }
}

/// Focus an adjacent control reached with Left/Right. When entering an entry
/// from the right, put the caret at the end; from the left, at the start.
fn focus_adjacent(widget: &gtk::Widget, from_right: bool) {
    focus_target(widget);
    if let Some(entry) = widget.downcast_ref::<gtk::Entry>() {
        entry.set_position(if from_right { -1 } else { 0 });
    }
}

fn step_spin_target(target: &gtk::Widget, forward: bool) -> bool {
    if let Some(spin) = target.downcast_ref::<gtk::SpinButton>() {
        if spin.adjustment().lower() >= 0.0 {
            let dir = if forward {
                gtk::SpinType::StepForward
            } else {
                gtk::SpinType::StepBackward
            };
            spin.spin(dir, 1.0);
            return true;
        }
    } else if let Some(row) = target.downcast_ref::<adw::SpinRow>() {
        let adj = row.adjustment();
        if adj.lower() >= 0.0 {
            row.update();
            let step = adj.step_increment().max(1.0);
            let delta = if forward { step } else { -step };
            let next = (row.value() + delta).clamp(adj.lower(), adj.upper());
            row.set_value(next);
            return true;
        }
    }
    false
}

fn consumes_horizontal_arrows(target: &gtk::Widget) -> bool {
    target.is::<gtk::Entry>()
        || target.is::<gtk::SearchEntry>()
        || target.is::<gtk::SpinButton>()
        || target.is::<adw::SpinRow>()
        || target.is::<adw::EntryRow>()
        || target
            .downcast_ref::<gtk::Label>()
            .is_some_and(gtk::Label::is_selectable)
}

fn collect_page_targets(page: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    collect_targets_rec(page, &mut out);
    out
}

fn collect_targets_rec(widget: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
    if !widget.is_visible() || !widget.is_sensitive() || widget.is::<gtk::Popover>() {
        return;
    }
    if let Some(expander) = widget.downcast_ref::<gtk::Expander>() {
        out.push(widget.clone());
        if expander.is_expanded()
            && let Some(child) = expander.child()
        {
            collect_targets_rec(&child, out);
        }
        return;
    }
    if is_atomic_target(widget) {
        out.push(widget.clone());
        return;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_targets_rec(&current, out);
        child = current.next_sibling();
    }
}

fn is_atomic_target(widget: &gtk::Widget) -> bool {
    if widget.is::<gtk::Entry>()
        || widget.is::<gtk::SearchEntry>()
        || widget.is::<gtk::SpinButton>()
        || widget.is::<adw::SpinRow>()
        || widget.is::<adw::EntryRow>()
        || widget.is::<adw::SwitchRow>()
        || widget.is::<adw::ComboRow>()
    {
        return true;
    }
    if widget.is::<adw::ActionRow>()
        || widget.is::<gtk::Button>()
        || widget.is::<gtk::CheckButton>()
    {
        return widget.is_focusable();
    }
    widget
        .downcast_ref::<gtk::Label>()
        .is_some_and(|label| label.is_selectable() && label.is_focusable())
}

fn group_into_rows(page: &gtk::Widget, targets: &[gtk::Widget]) -> Vec<Vec<usize>> {
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for (idx, target) in targets.iter().enumerate() {
        let same_row = rows
            .last()
            .and_then(|row| row.last())
            .is_some_and(|&prev| same_visual_row(page, &targets[prev], target));
        if same_row {
            rows.last_mut().expect("row exists").push(idx);
        } else {
            rows.push(vec![idx]);
        }
    }
    rows
}

/// Widget name of every page footer row. Its controls always form one
/// semantic row, independent of how far layout has progressed.
pub(crate) const PAGE_FOOTER_NAME: &str = "page-footer";

fn footer_of(widget: &gtk::Widget) -> Option<gtk::Widget> {
    let mut current = widget.parent();
    while let Some(w) = current {
        if w.widget_name() == PAGE_FOOTER_NAME {
            return Some(w);
        }
        current = w.parent();
    }
    None
}

fn same_visual_row(page: &gtk::Widget, a: &gtk::Widget, b: &gtk::Widget) -> bool {
    if let (Some(fa), Some(fb)) = (footer_of(a), footer_of(b))
        && fa == fb
    {
        return true;
    }
    // Never merge a scrolled content item with a footer button outside the scroller.
    if a.ancestor(gtk::ScrolledWindow::static_type())
        != b.ancestor(gtk::ScrolledWindow::static_type())
    {
        return false;
    }
    let (Some(ra), Some(rb)) = (a.compute_bounds(page), b.compute_bounds(page)) else {
        return false;
    };
    if ra.width() <= 0.0 || rb.width() <= 0.0 || ra.height() <= 0.0 || rb.height() <= 0.0 {
        return false;
    }
    let vertical_overlap =
        ra.y() < rb.y() + rb.height() - 2.0 && rb.y() < ra.y() + ra.height() - 2.0;
    let side_by_side = ra.x() + ra.width() <= rb.x() + 2.0 || rb.x() + rb.width() <= ra.x() + 2.0;
    vertical_overlap && side_by_side
}

fn closest_in_row(
    page: &gtk::Widget,
    targets: &[gtk::Widget],
    current_idx: usize,
    row: &[usize],
) -> usize {
    if row.len() == 1 {
        return row[0];
    }
    let Some(cur_bounds) = targets[current_idx].compute_bounds(page) else {
        return row[0];
    };
    let cur_cx = cur_bounds.x() + cur_bounds.width() / 2.0;
    row.iter()
        .copied()
        .min_by(|&a, &b| {
            let da = targets[a]
                .compute_bounds(page)
                .map_or(f32::INFINITY, |r| (r.x() + r.width() / 2.0 - cur_cx).abs());
            let db = targets[b]
                .compute_bounds(page)
                .map_or(f32::INFINITY, |r| (r.x() + r.width() / 2.0 - cur_cx).abs());
            da.total_cmp(&db)
        })
        .unwrap_or(row[0])
}
