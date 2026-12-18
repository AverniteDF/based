//! Searchable popover for choosing an installed font family as the primary draft.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;

use crate::core::appearance::{prioritize_font_family, valid_font_family};

const SAMPLE_TEXT: &str = "The quick brown fox jumps over the lazy dog";
static SAMPLE_ID: AtomicU64 = AtomicU64::new(0);

fn install_sample_css(popover: &gtk::Popover, css: &str) {
    let Some(display) = gtk::gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(css);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    popover.connect_destroy(move |_| {
        gtk::style_context_remove_provider_for_display(&display, &provider);
    });
}

fn matches_family(name: &str, query: &str) -> bool {
    let name = name.to_lowercase();
    let query = query.trim().to_lowercase();
    query.is_empty() || query.split_whitespace().all(|term| name.contains(term))
}

fn set_focus_visible(widget: &gtk::Widget) {
    if let Some(window) = widget
        .root()
        .and_then(|root| root.downcast::<gtk::Window>().ok())
    {
        window.set_focus_visible(true);
    }
}

fn focus_entry(entry: &gtk::Entry) {
    set_focus_visible(entry.upcast_ref());
    if !entry.grab_focus_without_selecting() {
        entry.grab_focus();
    }
    entry.set_position(-1);
}

fn visible_row(list: &gtk::ListBox, from_end: bool) -> Option<gtk::ListBoxRow> {
    let mut rows = Vec::new();
    let mut index = 0;
    while let Some(row) = list.row_at_index(index) {
        rows.push(row);
        index += 1;
    }
    if from_end {
        rows.reverse();
    }
    rows.into_iter().find(|row| row.is_visible())
}

/// Open a searchable popover anchored to `button`. Choosing a family moves it
/// to the front of the entry's fallback list; cancelling leaves the entry alone.
pub(super) fn present(button: &gtk::Button, entry: &gtk::Entry) {
    let current = entry.text();
    let current_families: Vec<String> = current
        .split(',')
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    let mut installed = BTreeMap::new();
    for family in button.pango_context().list_families() {
        let name = family.name().to_string();
        if !name.contains(',') && valid_font_family(&name) {
            installed.entry(name.to_lowercase()).or_insert(name);
        }
    }
    let families: Vec<String> = installed.into_values().collect();
    let current_index = current_families.iter().find_map(|wanted| {
        families
            .iter()
            .position(|name| name.to_lowercase() == *wanted)
    });

    let popover = gtk::Popover::new();
    popover.set_position(gtk::PositionType::Bottom);
    popover.set_autohide(true);
    popover.set_parent(button);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.set_margin_top(8);
    content.set_margin_bottom(8);
    content.set_margin_start(8);
    content.set_margin_end(8);
    content.set_size_request(420, -1);

    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search fonts"));
    content.append(&search);

    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.set_activate_on_single_click(true);

    let sample_id = SAMPLE_ID.fetch_add(1, Ordering::Relaxed);
    let mut sample_css = String::from("label.based-font-sample { font-size: 12pt; }\n");
    for (index, name) in families.iter().enumerate() {
        let sample_class = format!("based-font-sample-{sample_id}-{index}");
        sample_css.push_str(&format!(".{sample_class} {{ font-family: \"{name}\"; }}\n"));

        let name_label = gtk::Label::new(Some(name));
        name_label.add_css_class("based-font-name");
        name_label.set_xalign(0.0);
        name_label.set_hexpand(true);
        name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let sample_label = gtk::Label::new(Some(SAMPLE_TEXT));
        sample_label.add_css_class("based-font-sample");
        sample_label.add_css_class("dim-label");
        sample_label.add_css_class(&sample_class);
        sample_label.set_xalign(0.0);
        sample_label.set_hexpand(true);
        sample_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
        labels.set_margin_top(6);
        labels.set_margin_bottom(6);
        labels.set_margin_start(12);
        labels.set_margin_end(12);
        labels.append(&name_label);
        labels.append(&sample_label);
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&labels));
        list.append(&row);
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_propagate_natural_height(true);
    scroller.set_min_content_height(260);
    scroller.set_max_content_height(360);
    scroller.set_child(Some(&list));
    content.append(&scroller);

    let no_results = gtk::Label::new(Some("No matching fonts"));
    no_results.add_css_class("dim-label");
    no_results.set_margin_top(18);
    no_results.set_margin_bottom(18);
    no_results.set_visible(false);
    content.append(&no_results);
    popover.set_child(Some(&content));
    install_sample_css(&popover, &sample_css);

    let names = Rc::new(families);
    let chosen = Rc::new(Cell::new(false));
    let choose: Rc<dyn Fn(usize)> = {
        let names = names.clone();
        let weak_popover = popover.downgrade();
        let weak_entry = entry.downgrade();
        let chosen = chosen.clone();
        Rc::new(move |index| {
            let Some(name) = names.get(index) else {
                return;
            };
            let Some(entry) = weak_entry.upgrade() else {
                return;
            };
            let updated = prioritize_font_family(&entry.text(), name);
            if updated != entry.text() {
                entry.set_text(&updated);
            }
            chosen.set(true);
            if let Some(popover) = weak_popover.upgrade() {
                popover.popdown();
            }
        })
    };

    {
        let weak_list = list.downgrade();
        let weak_no_results = no_results.downgrade();
        let weak_scroller = scroller.downgrade();
        let names = names.clone();
        let filter: Rc<dyn Fn(&str)> = Rc::new(move |query| {
            let (Some(list), Some(no_results), Some(scroller)) = (
                weak_list.upgrade(),
                weak_no_results.upgrade(),
                weak_scroller.upgrade(),
            ) else {
                return;
            };
            let mut first_visible = None;
            let mut current_visible = None;
            for (index, name) in names.iter().enumerate() {
                let visible = matches_family(name, query);
                if let Some(row) = list.row_at_index(index as i32) {
                    row.set_visible(visible);
                    if visible {
                        first_visible.get_or_insert(index);
                        if current_index == Some(index) {
                            current_visible = Some(index);
                        }
                    }
                }
            }
            let any = first_visible.is_some();
            scroller.set_visible(any);
            no_results.set_visible(!any);
            let selected = if query.trim().is_empty() {
                current_visible.or(first_visible)
            } else {
                first_visible
            };
            let row = selected.and_then(|index| list.row_at_index(index as i32));
            list.select_row(row.as_ref());
        });
        filter("");
        let filter = filter.clone();
        search.connect_search_changed(move |search| filter(&search.text()));
    }

    {
        let choose = choose.clone();
        list.connect_row_activated(move |_, row| {
            choose(row.index() as usize);
        });
    }
    {
        let weak_list = list.downgrade();
        let choose = choose.clone();
        search.connect_activate(move |_| {
            let Some(list) = weak_list.upgrade() else {
                return;
            };
            if let Some(row) = list
                .selected_row()
                .filter(|row| row.is_visible())
                .or_else(|| visible_row(&list, false))
            {
                choose(row.index() as usize);
            }
        });
    }
    {
        let weak_list = list.downgrade();
        let weak_popover = popover.downgrade();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                if let Some(popover) = weak_popover.upgrade() {
                    popover.popdown();
                }
                return gtk::glib::Propagation::Stop;
            }
            let from_end = match key {
                gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => false,
                gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => true,
                _ => return gtk::glib::Propagation::Proceed,
            };
            let Some(list) = weak_list.upgrade() else {
                return gtk::glib::Propagation::Proceed;
            };
            if let Some(row) = visible_row(&list, from_end) {
                list.select_row(Some(&row));
                set_focus_visible(row.upcast_ref());
                row.grab_focus();
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
        });
        search.add_controller(keys);
    }
    {
        let weak_search = search.downgrade();
        let weak_list = list.downgrade();
        popover.connect_map(move |_| {
            let (Some(search), Some(list)) = (weak_search.upgrade(), weak_list.upgrade()) else {
                return;
            };
            if let Some(row) = list.selected_row() {
                row.grab_focus();
            }
            set_focus_visible(search.upcast_ref());
            search.grab_focus();
        });
    }
    {
        let weak_entry = entry.downgrade();
        popover.connect_closed(move |popover| {
            popover.unparent();
            if chosen.get()
                && let Some(entry) = weak_entry.upgrade()
            {
                focus_entry(&entry);
            }
        });
    }

    popover.popup();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_case_insensitively_across_whitespace_tokens() {
        assert!(matches_family("Fira Code", ""));
        assert!(matches_family("Fira Code", "  FIRA  "));
        assert!(matches_family("Fira Code", "fira cod"));
        assert!(matches_family("Fira Code", "code fira"));
        assert!(!matches_family("Fira Code", "fira serif"));
    }
}
