//! Paged 4x4 picker for common printable Unicode symbols in the plain-text editor.

use std::cell::Cell;
use std::rc::Rc;

use adw::prelude::*;

const GRID_COLUMNS: i32 = 4;
const GRID_SLOTS: usize = 16;

struct SymbolPage {
    name: &'static str,
    symbols: &'static [(char, &'static str)],
}

const PAGES: &[SymbolPage] = &[
    SymbolPage {
        name: "Common",
        symbols: &[
            ('—', "Em dash"),
            ('–', "En dash"),
            ('…', "Ellipsis"),
            ('•', "Bullet"),
            ('✓', "Check mark"),
            ('✗', "Ballot X"),
            ('★', "Star"),
            ('·', "Middle dot"),
            ('°', "Degree sign"),
            ('±', "Plus-minus sign"),
            ('×', "Multiplication sign"),
            ('÷', "Division sign"),
            ('©', "Copyright sign"),
            ('®', "Registered sign"),
            ('™', "Trademark sign"),
            ('§', "Section sign"),
        ],
    },
    SymbolPage {
        name: "Punctuation & Quotes",
        symbols: &[
            ('‘', "Left single quotation mark"),
            ('’', "Right single quotation mark"),
            ('“', "Left double quotation mark"),
            ('”', "Right double quotation mark"),
            ('‹', "Single left-pointing angle quotation mark"),
            ('›', "Single right-pointing angle quotation mark"),
            ('«', "Left-pointing double angle quotation mark"),
            ('»', "Right-pointing double angle quotation mark"),
            ('—', "Em dash"),
            ('–', "En dash"),
            ('…', "Ellipsis"),
            ('¶', "Pilcrow sign"),
            ('†', "Dagger"),
            ('‡', "Double dagger"),
        ],
    },
    SymbolPage {
        name: "Arrows",
        symbols: &[
            ('←', "Left arrow"),
            ('↑', "Up arrow"),
            ('↓', "Down arrow"),
            ('→', "Right arrow"),
            ('↔', "Left-right arrow"),
            ('↕', "Up-down arrow"),
            ('↖', "Up-left arrow"),
            ('↗', "Up-right arrow"),
            ('↘', "Down-right arrow"),
            ('↙', "Down-left arrow"),
            ('⇐', "Double left arrow"),
            ('⇒', "Double right arrow"),
            ('⇔', "Double left-right arrow"),
            ('↩', "Return arrow"),
            ('↪', "Rightward arrow with hook"),
            ('↻', "Clockwise open circle arrow"),
        ],
    },
    SymbolPage {
        name: "Math & Logic",
        symbols: &[
            ('±', "Plus-minus sign"),
            ('×', "Multiplication sign"),
            ('÷', "Division sign"),
            ('≠', "Not equal to"),
            ('≈', "Almost equal to"),
            ('≤', "Less than or equal to"),
            ('≥', "Greater than or equal to"),
            ('∞', "Infinity"),
            ('√', "Square root"),
            ('∑', "N-ary summation"),
            ('∫', "Integral"),
            ('∂', "Partial differential"),
            ('∀', "For all"),
            ('∃', "There exists"),
            ('∈', "Element of"),
            ('∉', "Not an element of"),
        ],
    },
    SymbolPage {
        name: "Greek",
        symbols: &[
            ('α', "Greek small letter alpha"),
            ('β', "Greek small letter beta"),
            ('γ', "Greek small letter gamma"),
            ('δ', "Greek small letter delta"),
            ('ε', "Greek small letter epsilon"),
            ('θ', "Greek small letter theta"),
            ('λ', "Greek small letter lambda"),
            ('μ', "Greek small letter mu"),
            ('π', "Greek small letter pi"),
            ('ρ', "Greek small letter rho"),
            ('σ', "Greek small letter sigma"),
            ('τ', "Greek small letter tau"),
            ('φ', "Greek small letter phi"),
            ('ω', "Greek small letter omega"),
            ('Δ', "Greek capital letter delta"),
            ('Ω', "Greek capital letter omega"),
        ],
    },
    SymbolPage {
        name: "Currency",
        symbols: &[
            ('€', "Euro sign"),
            ('£', "Pound sign"),
            ('¥', "Yen sign"),
            ('¢', "Cent sign"),
            ('₹', "Indian rupee sign"),
            ('₩', "Won sign"),
            ('₽', "Ruble sign"),
            ('₺', "Turkish lira sign"),
            ('₣', "French franc sign"),
            ('₴', "Hryvnia sign"),
            ('₿', "Bitcoin sign"),
            ('¤', "Currency sign"),
        ],
    },
    SymbolPage {
        name: "Fractions & Superscripts",
        symbols: &[
            ('½', "One half"),
            ('⅓', "One third"),
            ('⅔', "Two thirds"),
            ('¼', "One quarter"),
            ('¾', "Three quarters"),
            ('⅛', "One eighth"),
            ('⁰', "Superscript zero"),
            ('¹', "Superscript one"),
            ('²', "Superscript two"),
            ('³', "Superscript three"),
            ('⁴', "Superscript four"),
            ('⁵', "Superscript five"),
            ('⁶', "Superscript six"),
            ('⁷', "Superscript seven"),
            ('⁸', "Superscript eight"),
            ('⁹', "Superscript nine"),
        ],
    },
    SymbolPage {
        name: "Checklists & Shapes",
        symbols: &[
            ('☐', "Ballot box"),
            ('☑', "Ballot box with check"),
            ('☒', "Ballot box with X"),
            ('✓', "Check mark"),
            ('✗', "Ballot X"),
            ('•', "Bullet"),
            ('◦', "White bullet"),
            ('▪', "Black small square"),
            ('▫', "White small square"),
            ('▲', "Up-pointing triangle"),
            ('▼', "Down-pointing triangle"),
            ('◆', "Black diamond"),
        ],
    },
];

thread_local! {
    static LAST_PAGE: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn choose(parent: &impl IsA<gtk::Widget>, on_chosen: impl FnOnce(char) + 'static) {
    let dialog = adw::Dialog::builder()
        .title("Insert Symbol")
        .content_width(280)
        .build();

    let page_names: Vec<&str> = PAGES.iter().map(|page| page.name).collect();
    let initial_page = LAST_PAGE.get().min(PAGES.len().saturating_sub(1));
    let current_page = Rc::new(Cell::new(initial_page));

    let dropdown = gtk::DropDown::from_strings(&page_names);
    dropdown.set_selected(initial_page as u32);
    dropdown.set_hexpand(true);
    dropdown.update_property(&[gtk::accessible::Property::Label("Symbol category")]);

    let grid = gtk::Grid::builder()
        .column_homogeneous(true)
        .row_homogeneous(true)
        .column_spacing(4)
        .row_spacing(4)
        .build();

    let picked = Rc::new(Cell::new(None));
    let mut buttons = Vec::with_capacity(GRID_SLOTS);
    for slot in 0..GRID_SLOTS {
        let button = gtk::Button::with_label(" ");
        let weak = dialog.downgrade();
        let picked = picked.clone();
        let current_page = current_page.clone();
        button.connect_clicked(move |_| {
            let Some(&(symbol, _)) = PAGES
                .get(current_page.get())
                .and_then(|page| page.symbols.get(slot))
            else {
                return;
            };
            if let Some(dialog) = weak.upgrade() {
                picked.set(Some(symbol));
                if !dialog.close() {
                    picked.set(None);
                }
            }
        });
        grid.attach(
            &button,
            (slot as i32) % GRID_COLUMNS,
            (slot as i32) / GRID_COLUMNS,
            1,
            1,
        );
        buttons.push(button);
    }

    let populate = {
        let buttons = Rc::new(buttons);
        move |page_index: usize| {
            let symbols = PAGES.get(page_index).map_or(&[][..], |page| page.symbols);
            for (slot, button) in buttons.iter().enumerate() {
                if let Some(&(symbol, name)) = symbols.get(slot) {
                    button.set_label(&symbol.to_string());
                    button.set_tooltip_text(Some(name));
                    button.set_sensitive(true);
                } else {
                    button.set_label(" ");
                    button.set_tooltip_text(None);
                    button.set_sensitive(false);
                }
            }
        }
    };
    populate(initial_page);

    {
        let current_page = current_page.clone();
        dropdown.connect_selected_notify(move |dropdown| {
            let index = (dropdown.selected() as usize).min(PAGES.len().saturating_sub(1));
            current_page.set(index);
            LAST_PAGE.set(index);
            populate(index);
        });
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.set_margin_top(6);
    content.set_margin_bottom(18);
    content.append(&dropdown);
    content.append(&grid);

    let header = adw::HeaderBar::new();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));
    dialog.set_focus(Some(&dropdown));

    let on_chosen = Cell::new(Some(on_chosen));
    dialog.connect_closed(move |_| {
        if let Some(symbol) = picked.take()
            && let Some(callback) = on_chosen.take()
        {
            callback(symbol);
        }
    });
    dialog.present(Some(parent));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_fits_the_4x4_grid_and_has_printable_symbols() {
        assert!(!PAGES.is_empty());
        for page in PAGES {
            assert!(!page.name.is_empty());
            assert!(!page.symbols.is_empty());
            assert!(
                page.symbols.len() <= GRID_SLOTS,
                "page {} exceeds 16 slots",
                page.name
            );
            for &(symbol, name) in page.symbols {
                assert!(!symbol.is_control(), "control char in page {}", page.name);
                assert!(!symbol.is_whitespace(), "whitespace in page {}", page.name);
                assert!(!name.is_empty());
            }
        }
    }
}
