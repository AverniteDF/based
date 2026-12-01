//! Picker for individual Unicode characters in the plain-text editor.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

use super::dialogs::{self, Response};

const SYMBOLS: [(char, &str); 16] = [
    ('—', "Em dash"),
    ('…', "Ellipsis"),
    ('•', "Bullet"),
    ('✓', "Check mark"),
    ('←', "Left arrow"),
    ('↑', "Up arrow"),
    ('↓', "Down arrow"),
    ('→', "Right arrow"),
    ('±', "Plus-minus sign"),
    ('×', "Multiplication sign"),
    ('÷', "Division sign"),
    ('≠', "Not equal to"),
    ('°', "Degree sign"),
    ('©', "Copyright sign"),
    ('®', "Registered sign"),
    ('™', "Trademark sign"),
];

pub(super) fn choose(parent: &impl IsA<gtk::Widget>, on_chosen: impl FnOnce(char) + 'static) {
    let dialog = dialogs::build(
        "Insert Symbol",
        "Choose a symbol or enter a Unicode code point.",
        &[
            Response::new("cancel", "Cancel"),
            Response::suggested("insert", "Insert"),
        ],
        "insert",
        "cancel",
    );
    dialog.set_response_enabled("insert", false);

    let entry = gtk::Entry::builder()
        .placeholder_text("Code point, e.g. U+2192")
        .activates_default(true)
        .build();
    entry.update_property(&[gtk::accessible::Property::Label("Unicode code point")]);
    let weak = dialog.downgrade();
    entry.connect_changed(move |entry| {
        if let Some(dialog) = weak.upgrade() {
            dialog.set_response_enabled("insert", parse_code_point(&entry.text()).is_some());
        }
    });

    let grid = gtk::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(4)
        .row_spacing(4)
        .build();
    let picked = Rc::new(Cell::new(None));
    for (index, (symbol, name)) in SYMBOLS.into_iter().enumerate() {
        let button = gtk::Button::with_label(&symbol.to_string());
        button.set_tooltip_text(Some(name));
        let weak = dialog.downgrade();
        let picked = picked.clone();
        button.connect_clicked(move |_| {
            if let Some(dialog) = weak.upgrade() {
                picked.set(Some(symbol));
                if !dialog.close() {
                    picked.set(None);
                }
            }
        });
        grid.attach(&button, (index % 4) as i32, (index / 4) as i32, 1, 1);
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.append(&grid);
    content.append(&entry);
    dialog.set_extra_child(Some(&content));
    dialog.set_focus(Some(&entry));
    dialogs::choose(&dialog, parent, move |response| {
        let symbol = if response == "insert" {
            parse_code_point(&entry.text())
        } else {
            picked.take()
        };
        if let Some(symbol) = symbol {
            on_chosen(symbol);
        }
    });
}

fn parse_code_point(input: &str) -> Option<char> {
    let input = input.trim();
    let hex = input
        .strip_prefix("U+")
        .or_else(|| input.strip_prefix("u+"))
        .unwrap_or(input);
    if hex.len() > 6 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16)
        .ok()
        .and_then(char::from_u32)
        .filter(|symbol| !symbol.is_control())
}
