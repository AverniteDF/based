//! Editing behaviour of the main window: inserted line endings, the Tab
//! key, indentation editing, trailing-whitespace find and trim, EOL
//! conversion, word wrap and the read-only state.

use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib::variant::ToVariant;
use gtk::{gdk, gio, glib};
use sourceview5::prelude::{BufferExt, ViewExt};

use crate::core::eol;
use crate::core::indent::{self, IndentOperation};
use crate::core::insert::{self, InsertError};
use crate::core::sort::{self, SortMode};
use crate::core::textlines;
use crate::core::textstats::{self, LineEnding};
use crate::core::whitespace;
use crate::core::wrap;
use crate::ui::dialogs::{self, Response};
use crate::ui::insert_symbol_dialog;
use crate::ui::status_bar::WhitespaceFind;
use crate::ui::toast::ToastKind;

use super::tab::DocumentTab;
use super::{AppWindow, add_action};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TrimSide {
    Leading,
    Trailing,
}

fn read_only_edit_key(
    key: gdk::Key,
    state: gdk::ModifierType,
    consumed: gdk::ModifierType,
) -> bool {
    use gdk::{Key, ModifierType as Mod};

    let shortcuts =
        Mod::CONTROL_MASK | Mod::ALT_MASK | Mod::SUPER_MASK | Mod::META_MASK | Mod::HYPER_MASK;
    let modifiers = state & (shortcuts | Mod::SHIFT_MASK);
    let ctrl = Mod::CONTROL_MASK;
    let ctrl_shift = ctrl | Mod::SHIFT_MASK;
    let lower = key.to_lower();
    // These edit actions are disabled in a read-only view; their keyboard
    // shortcuts would otherwise vanish without reaching an edit signal.
    if (modifiers == ctrl
        && matches!(
            lower,
            Key::z | Key::y | Key::bracketleft | Key::bracketright
        ))
        || (modifiers == ctrl_shift
            && matches!(
                lower,
                Key::z | Key::bracketleft | Key::bracketright | Key::braceleft | Key::braceright
            ))
    {
        return true;
    }
    if (state & !consumed).intersects(shortcuts) {
        return false;
    }
    matches!(
        key,
        Key::Return | Key::KP_Enter | Key::ISO_Enter | Key::Undo | Key::Redo
    ) || key.to_unicode().is_some_and(|ch| !ch.is_control())
}

impl AppWindow {
    /// Connect window-level editing actions. Called once from `connect_signals`.
    pub(super) fn connect_editing(this: &Rc<Self>) {
        let window = &this.window;
        let word_wrap = gio::SimpleAction::new_stateful("word-wrap", None, &true.to_variant());
        let weak = Rc::downgrade(this);
        word_wrap.connect_change_state(move |action, state| {
            let (Some(this), Some(state)) = (weak.upgrade(), state) else {
                return;
            };
            let Some(enabled) = state.get::<bool>() else {
                return;
            };
            let tab = this.active_tab();
            this.set_word_wrap_for(&tab, enabled);
            action.set_state(state);
        });
        window.add_action(&word_wrap);

        let read_only_action =
            gio::SimpleAction::new_stateful("read-only", None, &false.to_variant());
        let weak = Rc::downgrade(this);
        read_only_action.connect_change_state(move |_, state| {
            let (Some(this), Some(wanted)) =
                (weak.upgrade(), state.and_then(|state| state.get::<bool>()))
            else {
                return;
            };
            let tab = this.active_tab();
            if !tab.diff_active() {
                tab.status.dismiss_mode_menu();
                tab.editor_view.grab_focus();
                this.set_read_only_for(&tab, wanted);
            }
        });
        window.add_action(&read_only_action);

        add_action(window, this, "convert-eol-crlf", |this| {
            this.convert_line_endings(LineEnding::CrLf)
        });
        add_action(window, this, "convert-eol-lf", |this| {
            this.convert_line_endings(LineEnding::Lf)
        });
        add_action(window, this, "indent-add-space", |this| {
            this.edit_indentation(IndentOperation::AddSpace)
        });
        add_action(window, this, "indent-remove-space", |this| {
            this.edit_indentation(IndentOperation::RemoveSpace)
        });
        add_action(window, this, "indent-increase-include-empty", |this| {
            this.edit_indentation(IndentOperation::IncreaseIncludeEmpty)
        });
        add_action(window, this, "indent-decrease-no-flattening", |this| {
            this.edit_indentation(IndentOperation::DecreaseNoFlattening)
        });
        add_action(window, this, "indent-double", |this| {
            this.edit_indentation(IndentOperation::Double)
        });
        add_action(window, this, "indent-halve", |this| {
            this.edit_indentation(IndentOperation::Halve)
        });
        add_action(window, this, "find-next-trailing-whitespace", |this| {
            this.find_whitespace_issue(WhitespaceFind::Trailing, true)
        });
        add_action(window, this, "find-next-non-empty-blank-line", |this| {
            this.find_whitespace_issue(WhitespaceFind::Blank, true)
        });
        add_action(window, this, "find-next-mixed-whitespace", |this| {
            this.find_whitespace_issue(WhitespaceFind::MixedWhitespace, true)
        });
        add_action(window, this, "find-next-mixed-indentation", |this| {
            this.find_whitespace_issue(WhitespaceFind::MixedIndentation, true)
        });
        add_action(window, this, "trim-leading-whitespace", |this| {
            this.trim_leading_whitespace()
        });
        add_action(window, this, "trim-trailing-whitespace", |this| {
            this.trim_trailing_whitespace()
        });
        add_action(window, this, "trim-blank-lines-remove", |this| {
            this.trim_blank_lines_remove()
        });
        add_action(window, this, "trim-blank-lines-strip", |this| {
            this.trim_blank_lines_strip()
        });
        // Sensitivity-only action for the Trim Whitespace submenu heading.
        add_action(window, this, "trim-whitespace-menu", |_| {});

        add_action(window, this, "change-case-upper", |this| {
            this.change_case(sourceview5::ChangeCaseType::Upper);
        });
        add_action(window, this, "change-case-lower", |this| {
            this.change_case(sourceview5::ChangeCaseType::Lower);
        });
        add_action(window, this, "change-case-toggle", |this| {
            this.change_case(sourceview5::ChangeCaseType::Toggle);
        });
        add_action(window, this, "change-case-title", |this| {
            this.change_case(sourceview5::ChangeCaseType::Title);
        });
        // Sensitivity-only action for the Change Case submenu heading.
        add_action(window, this, "change-case-menu", |_| {});

        add_action(window, this, "unwrap-lines", |this| this.unwrap_lines());
        add_action(window, this, "sort-ascending", |this| {
            this.sort_lines(SortMode::Ascending)
        });
        add_action(window, this, "sort-descending", |this| {
            this.sort_lines(SortMode::Descending)
        });
        add_action(window, this, "sort-case-sensitive-ascending", |this| {
            this.sort_lines(SortMode::CaseSensitiveAscending)
        });
        add_action(window, this, "sort-case-sensitive-descending", |this| {
            this.sort_lines(SortMode::CaseSensitiveDescending)
        });
        add_action(window, this, "sort-natural-ascending", |this| {
            this.sort_lines(SortMode::NaturalAscending)
        });
        add_action(window, this, "sort-natural-descending", |this| {
            this.sort_lines(SortMode::NaturalDescending)
        });
        add_action(window, this, "sort-reverse", |this| {
            this.sort_lines(SortMode::Reverse)
        });
        add_action(window, this, "sort-remove-duplicates", |this| {
            this.sort_lines(SortMode::RemoveDuplicates)
        });
        // Sensitivity-only actions for submenu headings.
        add_action(window, this, "wrap-lines-menu", |_| {});
        add_action(window, this, "sort-menu", |_| {});
        add_action(window, this, "insert-menu", |_| {});
        add_action(window, this, "format-menu", |_| {});

        add_action(window, this, "insert-symbol", |this| {
            this.request_insert_symbol()
        });
        add_action(window, this, "insert-path", |this| {
            this.request_insert_path()
        });
        add_action(window, this, "insert-folder-path", |this| {
            this.request_insert_folder_path()
        });
        add_action(window, this, "insert-file", |this| {
            this.request_insert_file()
        });

        let spelling_suggestion =
            gio::SimpleAction::new("spelling-suggestion", Some(glib::VariantTy::STRING));
        let weak = Rc::downgrade(this);
        spelling_suggestion.connect_activate(move |_, parameter| {
            if let (Some(this), Some(suggestion)) =
                (weak.upgrade(), parameter.and_then(glib::Variant::str))
            {
                this.apply_spelling_suggestion(suggestion);
            }
        });
        window.add_action(&spelling_suggestion);

        add_action(window, this, "next-misspelled-word", |this| {
            this.jump_to_misspelled_word(true)
        });
        add_action(window, this, "previous-misspelled-word", |this| {
            this.jump_to_misspelled_word(false)
        });
        add_action(window, this, "spelling-add", |this| {
            this.add_spelling_word()
        });
        add_action(window, this, "edit-personal-dictionary", |this| {
            this.open_personal_dictionary_from_shortcut();
        });

        // Handle F12 / Shift+F12 / Ctrl+F12 directly instead of via
        // `set_accels_for_action`: GTK 4.18's ShortcutController can match a
        // plain `F12` trigger on `Ctrl+F12` on some keymaps.
        let spelling_keys = gtk::EventControllerKey::new();
        spelling_keys.set_name(Some("based-spelling-keys"));
        spelling_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        spelling_keys.connect_key_pressed(move |_, key, _, state| {
            let Some(action) = f12_action(key, state) else {
                return glib::Propagation::Proceed;
            };
            let Some(this) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if this.window.visible_dialog().is_some() {
                return glib::Propagation::Proceed;
            }
            this.dispatch_f12_action(action);
            glib::Propagation::Stop
        });
        window.add_controller(spelling_keys);
    }

    fn dispatch_f12_action(self: &Rc<Self>, action: F12Action) {
        match action {
            F12Action::NextMisspelled => self.jump_to_misspelled_word(true),
            F12Action::PreviousMisspelled => self.jump_to_misspelled_word(false),
            F12Action::EditPersonalDictionary => self.open_personal_dictionary_from_shortcut(),
        }
    }

    fn open_personal_dictionary_from_shortcut(self: &Rc<Self>) {
        let language = self.behavior.borrow().spell_check_language.clone();
        match language {
            Some(language) => self.edit_personal_dictionary(&language),
            None => self.toast(ToastKind::Warning, "Spell Check Language is Off"),
        }
    }

    /// Add the currently targeted unrecognized word to the personal dictionary
    /// and advance to the next unrecognized word in the last navigation
    /// direction.
    fn add_spelling_word(&self) {
        let tab = self.active_tab();
        if tab.diff_active()
            || tab.markdown_active()
            || tab.flags.read_only.get()
            || tab.is_process_tab()
            || !tab.editor_view.is_editable()
            || !tab.speller.borrow().is_enabled()
        {
            return;
        }
        let Some(target) = tab.spelling_target.borrow_mut().take() else {
            return;
        };
        tab.speller.borrow_mut().add_word(&target.word);
        self.toast(
            ToastKind::Success,
            &format!("Added \"{}\" to dictionary", target.word),
        );
        let forward = tab.last_spell_nav_forward.get();
        self.jump_to_misspelled_word(forward);
    }

    /// Move to and select the next or previous unrecognized word in an
    /// editable editor tab when Spell Check is enabled. No-op otherwise and
    /// silent when no unrecognized word is found.
    fn jump_to_misspelled_word(&self, forward: bool) {
        let tab = self.active_tab();
        if tab.diff_active()
            || tab.markdown_active()
            || tab.flags.read_only.get()
            || tab.is_process_tab()
            || !tab.editor_view.is_editable()
        {
            return;
        }
        if !tab.speller.borrow().is_enabled() {
            self.toast(ToastKind::Warning, "Spell Check Language is Off");
            return;
        }
        tab.last_spell_nav_forward.set(forward);
        let buffer = &tab.editor_buffer;
        let menu_visible = tab.editor_spelling_menu.is_visible();
        // While the Spelling popover owns focus, the editor selection can be
        // dropped; step from the word the popover is showing rather than from
        // a cursor left at that word's start.
        let target_bounds = if menu_visible {
            tab.spelling_target
                .borrow()
                .as_ref()
                .map(|target| (target.start, target.end))
        } else {
            None
        };
        let (sel_start, sel_end) = match target_bounds {
            Some(bounds) => bounds,
            None => {
                let (sel_start, sel_end) = match buffer.selection_bounds() {
                    Some((start, end)) => (start.offset() as usize, end.offset() as usize),
                    None => {
                        let cursor = buffer.iter_at_mark(&buffer.get_insert()).offset() as usize;
                        (cursor, cursor)
                    }
                };
                if sel_start <= sel_end {
                    (sel_start, sel_end)
                } else {
                    (sel_end, sel_start)
                }
            }
        };
        if !menu_visible && sel_start < sel_end {
            let start_iter = buffer.iter_at_offset(sel_start as i32);
            let end_iter = buffer.iter_at_offset(sel_end as i32);
            let slice = buffer.slice(&start_iter, &end_iter, true);
            if let Some(mut target) =
                crate::core::spelling::word_in_selection(slice.as_str(), 0, sel_end - sel_start)
            {
                let misspelled = !tab.speller.borrow_mut().check_word(&target.word);
                if misspelled {
                    target.start += sel_start;
                    target.end += sel_start;
                    let suggestions = tab.speller.borrow_mut().suggestions(&target.word);
                    let word = target.word.clone();
                    tab.spelling_target.replace(Some(target));
                    tab.show_spelling_menu(&word, &suggestions);
                    return;
                }
            }
        }
        // Slice along line boundaries so a segment (e.g. a URL or snake_case
        // identifier) spanning the cursor is never split in half, and only
        // read the wraparound portion of the buffer when needed.
        let found = {
            let mut speller = tab.speller.borrow_mut();
            if forward {
                let mut line_start = buffer.iter_at_offset(sel_end as i32);
                line_start.set_line_offset(0);
                let base = line_start.offset().max(0) as usize;
                let end = buffer.end_iter();
                let slice = buffer.slice(&line_start, &end, true);
                crate::core::spelling::find_misspelled_forward(
                    slice.as_str(),
                    sel_end.saturating_sub(base),
                    None,
                    |word| speller.check_word(word),
                )
                .map(|mut word| {
                    word.start += base;
                    word.end += base;
                    word
                })
                .or_else(|| {
                    let start = buffer.start_iter();
                    let mut line_end = buffer.iter_at_offset(sel_end as i32);
                    if !line_end.ends_line() {
                        line_end.forward_to_line_end();
                    }
                    let slice = buffer.slice(&start, &line_end, true);
                    crate::core::spelling::find_misspelled_forward(
                        slice.as_str(),
                        0,
                        Some(sel_end),
                        |word| speller.check_word(word),
                    )
                })
            } else {
                let start = buffer.start_iter();
                let mut line_end = buffer.iter_at_offset(sel_start as i32);
                if !line_end.ends_line() {
                    line_end.forward_to_line_end();
                }
                let slice = buffer.slice(&start, &line_end, true);
                crate::core::spelling::find_misspelled_backward(
                    slice.as_str(),
                    Some(sel_start),
                    None,
                    |word| speller.check_word(word),
                )
                .or_else(|| {
                    let mut line_start = buffer.iter_at_offset(sel_start as i32);
                    line_start.set_line_offset(0);
                    let base = line_start.offset().max(0) as usize;
                    let end = buffer.end_iter();
                    let slice = buffer.slice(&line_start, &end, true);
                    crate::core::spelling::find_misspelled_backward(
                        slice.as_str(),
                        None,
                        Some(sel_start.saturating_sub(base)),
                        |word| speller.check_word(word),
                    )
                    .map(|mut word| {
                        word.start += base;
                        word.end += base;
                        word
                    })
                })
            }
        };
        let Some(target) = found else {
            tab.spelling_target.replace(None);
            tab.hide_spelling_menu();
            return;
        };
        let start_iter = buffer.iter_at_offset(target.start as i32);
        let end_iter = buffer.iter_at_offset(target.end as i32);
        buffer.select_range(&start_iter, &end_iter);
        let mut scroll_iter = buffer.iter_at_offset(target.start as i32);
        tab.editor_view
            .scroll_to_iter(&mut scroll_iter, 0.1, false, 0.0, 0.3);
        let suggestions = tab.speller.borrow_mut().suggestions(&target.word);
        let word = target.word.clone();
        tab.spelling_target.replace(Some(target));
        tab.show_spelling_menu(&word, &suggestions);
    }

    /// Replace the word stored when the context menu opened with `suggestion`,
    /// leaving any surrounding whitespace untouched and putting the cursor
    /// immediately after the replacement.
    fn apply_spelling_suggestion(&self, suggestion: &str) {
        let tab = self.active_tab();
        if tab.diff_active()
            || tab.markdown_active()
            || tab.flags.read_only.get()
            || tab.is_process_tab()
            || !tab.editor_view.is_editable()
            || suggestion.is_empty()
            || suggestion.chars().any(char::is_control)
        {
            return;
        }
        let Some(target) = tab.spelling_target.borrow_mut().take() else {
            return;
        };

        let buffer = &tab.editor_buffer;
        let mut start = buffer.iter_at_offset(target.start as i32);
        let mut end = buffer.iter_at_offset(target.end as i32);
        // Focus moving into the Spelling popover can drop the editor
        // selection, so validate and replace the stored target range itself
        // rather than requiring a live matching selection.
        if start.offset() != target.start as i32
            || end.offset() != target.end as i32
            || buffer.slice(&start, &end, true).as_str() != target.word
        {
            return;
        }

        tab.begin_editor_action();
        buffer.delete(&mut start, &mut end);
        let mut insert_at = buffer.iter_at_offset(target.start as i32);
        buffer.insert(&mut insert_at, suggestion);
        let cursor = buffer.iter_at_offset(
            (target.start + suggestion.chars().count()).min(buffer.char_count() as usize) as i32,
        );
        buffer.place_cursor(&cursor);
        buffer.end_user_action();
        tab.hide_spelling_menu();
        tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
        tab.editor_view.grab_focus();
    }

    /// Connect per-tab editing signals (insert filter, undo/redo, Tab key,
    /// read-only feedback). Called when each `DocumentTab` is created.
    pub(super) fn connect_tab_editing(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        Self::connect_read_only_feedback(this, tab);

        // Allow F12 / Shift+F12 / Ctrl+F12 to keep working while the
        // standalone Spelling popover is open, reusing the popover on step.
        {
            let key_controller = gtk::EventControllerKey::new();
            key_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            key_controller.connect_key_pressed(move |_, key, _, state| {
                if let Some(action) = f12_action(key, state) {
                    if let Some(this) = weak.upgrade() {
                        if action == F12Action::EditPersonalDictionary
                            && let Some(tab) = weak_tab.upgrade()
                        {
                            tab.hide_spelling_menu();
                        }
                        this.dispatch_f12_action(action);
                    }
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            tab.editor_spelling_menu.add_controller(key_controller);
        }

        // Keep inserted line endings consistent with the document, and record
        // indentation inserted during an auto-indented Enter so an immediate
        // plain BackSpace can erase the whole range at once.
        {
            let weak_tab = Rc::downgrade(tab);
            tab.editor_buffer
                .connect_insert_text(move |buffer, iter, text| {
                    let Some(tab) = weak_tab.upgrade() else {
                        return;
                    };
                    if tab.flags.is_loading() || tab.flags.in_undo_redo.get() {
                        tab.awaiting_auto_indent.set(false);
                        tab.pending_auto_indent.set(None);
                        return;
                    }
                    let target = tab.doc.borrow().line_ending();
                    let convert_breaks = target != LineEnding::Mixed
                        && !tab.flags.keep_inserted_line_endings.get()
                        && textlines::has_break(text);
                    if convert_breaks {
                        let converted = eol::convert_line_endings(text, target);
                        if converted != text {
                            buffer.stop_signal_emission_by_name("insert-text");
                            buffer.insert(iter, &converted);
                            return;
                        }
                    }
                    if tab.awaiting_auto_indent.get() {
                        match auto_indent_insert_len(text) {
                            AutoIndentInsert::Indent(len) => {
                                let total = text.chars().count() as i32;
                                let start = iter.offset() + total - len as i32;
                                let end = iter.offset() + total;
                                tab.pending_auto_indent.set(Some((start, end)));
                                tab.awaiting_auto_indent.set(false);
                            }
                            AutoIndentInsert::BreakOnly => {}
                            AutoIndentInsert::Other => {
                                tab.awaiting_auto_indent.set(false);
                                tab.pending_auto_indent.set(None);
                            }
                        }
                    } else if tab.pending_auto_indent.get().is_some() {
                        tab.pending_auto_indent.set(None);
                    }
                });
        }

        // Clear any pending auto-indent range if the cursor moves away or a
        // selection is made (e.g. via mouse click).
        {
            let weak_tab = Rc::downgrade(tab);
            tab.editor_buffer
                .connect_notify_local(Some("cursor-position"), move |buffer, _| {
                    let Some(tab) = weak_tab.upgrade() else {
                        return;
                    };
                    if tab.awaiting_auto_indent.get() {
                        return;
                    }
                    if let Some((_, end)) = tab.pending_auto_indent.get()
                        && (buffer.has_selection() || buffer.cursor_position() != end)
                    {
                        tab.pending_auto_indent.set(None);
                    }
                });
        }

        // Keep the Tab, Shift+Tab, Space/Shift+Space, and auto-indent BackSpace
        // editing semantics independent of GTK defaults.
        let tab_keys = gtk::EventControllerKey::new();
        tab_keys.set_name(Some("based-tab-editing-keys"));
        tab_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab_keys.connect_key_pressed(move |_, keyval, _, state| {
                let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                    return glib::Propagation::Proceed;
                };
                if !tab.editor_view.is_editable() {
                    tab.awaiting_auto_indent.set(false);
                    tab.pending_auto_indent.set(None);
                    return glib::Propagation::Proceed;
                }
                let ctrl_super_meta = gdk::ModifierType::CONTROL_MASK
                    | gdk::ModifierType::SUPER_MASK
                    | gdk::ModifierType::META_MASK;
                if state.intersects(ctrl_super_meta) {
                    tab.awaiting_auto_indent.set(false);
                    tab.pending_auto_indent.set(None);
                    return glib::Propagation::Proceed;
                }
                let alt = state.contains(gdk::ModifierType::ALT_MASK);
                let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
                if alt {
                    tab.awaiting_auto_indent.set(false);
                    tab.pending_auto_indent.set(None);
                    if keyval == gdk::Key::space
                        && this.press_space_for(
                            &tab,
                            if shift {
                                IndentOperation::RemoveSpaceSkipEmpty
                            } else {
                                IndentOperation::AddSpaceSkipEmpty
                            },
                        )
                    {
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                if !shift
                    && matches!(
                        keyval,
                        gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
                    )
                {
                    if tab.editor_view.is_auto_indent() && advance_pending_auto_indent(&tab) {
                        return glib::Propagation::Stop;
                    }
                    tab.pending_auto_indent.set(None);
                    tab.awaiting_auto_indent
                        .set(tab.editor_view.is_auto_indent());
                    return glib::Propagation::Proceed;
                }
                if !shift && keyval == gdk::Key::BackSpace {
                    tab.awaiting_auto_indent.set(false);
                    if erase_pending_auto_indent(&tab) {
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                tab.awaiting_auto_indent.set(false);
                tab.pending_auto_indent.set(None);
                match keyval {
                    gdk::Key::Tab => this.press_tab_for(&tab, shift),
                    gdk::Key::ISO_Left_Tab => this.press_tab_for(&tab, true),
                    gdk::Key::space
                        if this.press_space_for(
                            &tab,
                            if shift {
                                IndentOperation::RemoveSpace
                            } else {
                                IndentOperation::AddSpace
                            },
                        ) => {}
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            });
        }
        tab.editor_view.add_controller(tab_keys);

        let whitespace_keys = gtk::EventControllerKey::new();
        whitespace_keys.set_name(Some("based-whitespace-keys"));
        whitespace_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            whitespace_keys.connect_key_pressed(move |_, key, _, state| {
                use gtk::gdk::{Key, ModifierType as Mod};

                if !matches!(key, Key::space | Key::KP_Space) {
                    return glib::Propagation::Proceed;
                }
                let modifiers = state & gtk::accelerator_get_default_mod_mask();
                if modifiers & !(Mod::SHIFT_MASK | Mod::ALT_MASK) != Mod::CONTROL_MASK {
                    return glib::Propagation::Proceed;
                }
                let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                    return glib::Propagation::Proceed;
                };
                if this.window.visible_dialog().is_some()
                    || tab.diff_active()
                    || tab.markdown_active()
                    || tab.process_log_active()
                {
                    return glib::Propagation::Proceed;
                }
                let forward = !modifiers.contains(Mod::SHIFT_MASK);
                this.select_current_whitespace_issue_for(&tab, forward);
                glib::Propagation::Stop
            });
        }
        tab.editor_view.add_controller(whitespace_keys);
    }

    fn connect_read_only_feedback(this: &Rc<Self>, tab: &Rc<DocumentTab>) {
        for signal in [
            "insert-at-cursor",
            "backspace",
            "delete-from-cursor",
            "cut-clipboard",
            "paste-clipboard",
        ] {
            let weak = Rc::downgrade(this);
            let weak_tab = Rc::downgrade(tab);
            tab.editor_view.connect_local(signal, false, move |_| {
                if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                    && this.reject_read_only_edit_for(&tab)
                {
                    tab.editor_view.stop_signal_emission_by_name(signal);
                }
                None
            });
        }

        let keys = gtk::EventControllerKey::new();
        keys.set_name(Some("based-read-only-keys"));
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        let weak_tab = Rc::downgrade(tab);
        keys.connect_key_pressed(move |controller, key, _, state| {
            let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade()) else {
                return glib::Propagation::Proceed;
            };
            if key == gdk::Key::Escape {
                tab.status.dismiss_read_only_warning();
            }
            if !tab.flags.read_only.get() {
                return glib::Propagation::Proceed;
            }
            let consumed = controller
                .current_event()
                .and_then(|event| event.downcast::<gdk::KeyEvent>().ok())
                .map_or_else(gdk::ModifierType::empty, |event| event.consumed_modifiers());
            if read_only_edit_key(key, state, consumed) && this.reject_read_only_edit_for(&tab) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        tab.editor_view.add_controller(keys);

        let primary_paste = gtk::GestureClick::new();
        primary_paste.set_button(gdk::BUTTON_MIDDLE);
        primary_paste.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(this);
        let weak_tab = Rc::downgrade(tab);
        primary_paste.connect_pressed(move |gesture, _, _, _| {
            if let (Some(this), Some(tab)) = (weak.upgrade(), weak_tab.upgrade())
                && tab.editor_view.settings().is_gtk_enable_primary_paste()
                && this.reject_read_only_edit_for(&tab)
            {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        tab.editor_view.add_controller(primary_paste);
    }

    fn reject_read_only_edit_for(&self, tab: &DocumentTab) -> bool {
        if !tab.flags.read_only.get() || tab.diff_active() {
            return false;
        }
        if self.window.visible_dialog().is_none() {
            tab.status.warn_read_only();
        }
        true
    }

    /// Sync window-level word-wrap, read-only and edit actions to `tab`.
    pub(super) fn sync_editing_actions_for(&self, tab: &DocumentTab) {
        tab.sync_editor_history_actions();
        let in_editor = !tab.diff_active() && !tab.markdown_active() && !tab.process_log_active();
        let read_only = tab.flags.read_only.get();
        let locked_read_only = tab.flags.locked_read_only.get();
        if let Some(action) = self.lookup_simple_action("word-wrap") {
            action.set_state(&tab.word_wrap.get().to_variant());
            action.set_enabled(in_editor);
        }
        if let Some(action) = self.lookup_simple_action("read-only") {
            action.set_state(&read_only.to_variant());
            action.set_enabled(in_editor && !locked_read_only);
        }
        self.set_edit_actions_enabled(in_editor && !read_only);
    }

    /// Enable or disable word wrap on `tab`.
    pub(super) fn set_word_wrap_for(&self, tab: &DocumentTab, enabled: bool) {
        tab.word_wrap.set(enabled);
        tab.editor_view.set_wrap_mode(if enabled {
            gtk::WrapMode::WordChar
        } else {
            gtk::WrapMode::None
        });
        if self.is_active_tab(tab)
            && let Some(action) = self.lookup_simple_action("word-wrap")
        {
            action.set_state(&enabled.to_variant());
        }
    }

    /// Lock or unlock the editor for `tab`.
    pub(super) fn set_read_only_for(&self, tab: &DocumentTab, read_only: bool) {
        let effective = if tab.flags.locked_read_only.get() {
            true
        } else {
            read_only
        };
        tab.flags.read_only.set(effective);
        tab.editor_view.set_editable(!effective);
        if self.is_active_tab(tab) {
            self.sync_editing_actions_for(tab);
            self.update_search_actions();
        }
        self.update_status_for(tab);
        self.update_title_for(tab);
    }

    /// Enable or disable the context-menu actions that edit the text.
    fn set_edit_actions_enabled(&self, enabled: bool) {
        for name in [
            "indent-add-space",
            "indent-remove-space",
            "indent-increase-include-empty",
            "indent-decrease-no-flattening",
            "indent-double",
            "indent-halve",
            "trim-leading-whitespace",
            "trim-trailing-whitespace",
            "trim-blank-lines-remove",
            "trim-blank-lines-strip",
            "trim-whitespace-menu",
            "change-case-upper",
            "change-case-lower",
            "change-case-toggle",
            "change-case-title",
            "change-case-menu",
            "unwrap-lines",
            "wrap-lines-menu",
            "sort-ascending",
            "sort-descending",
            "sort-case-sensitive-ascending",
            "sort-case-sensitive-descending",
            "sort-natural-ascending",
            "sort-natural-descending",
            "sort-reverse",
            "sort-remove-duplicates",
            "sort-menu",
            "insert-menu",
            "format-menu",
            "insert-symbol",
            "insert-path",
            "insert-folder-path",
            "insert-file",
        ] {
            self.set_action_enabled(name, enabled);
        }
    }

    fn insert_indent_at_cursor_for(&self, tab: &DocumentTab) {
        let buffer = &tab.editor_buffer;
        tab.begin_editor_action();
        if tab.editor_view.overwrites() {
            let mut start = buffer.iter_at_mark(&buffer.get_insert());
            if !start.ends_line() {
                let mut end = start;
                end.forward_char();
                buffer.delete(&mut start, &mut end);
            }
        }
        let behavior = self.behavior.borrow().clone();
        let style = behavior.indentation_character;
        buffer.insert_at_cursor(
            &style
                .unit()
                .repeat(style.step(behavior.spaces_per_indent as usize)),
        );
        buffer.end_user_action();
    }

    #[cfg(test)]
    pub(super) fn press_tab(&self, outdent: bool) {
        let tab = self.active_tab();
        self.press_tab_for(&tab, outdent);
    }

    fn press_tab_for(&self, tab: &DocumentTab, outdent: bool) {
        let buffer = &tab.editor_buffer;
        let selection = tab.selection_offsets();

        if selection.is_none() && !outdent {
            self.insert_indent_at_cursor_for(tab);
        } else {
            let text = tab.current_text();
            let lines = selection
                .and_then(|(start, end)| textstats::selection_stats(&text, start, end))
                .map(|selection| selection.line_range())
                .unwrap_or_else(|| {
                    let line = buffer
                        .iter_at_offset(buffer.cursor_position())
                        .line()
                        .max(0) as usize;
                    line..=line
                });

            let operation = if outdent {
                IndentOperation::DecreaseNoFlattening
            } else {
                IndentOperation::IncreaseIncludeEmpty
            };
            self.apply_indentation_for(tab, &text, operation, Some(lines));
        }

        tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
    }

    fn press_space_for(&self, tab: &DocumentTab, operation: IndentOperation) -> bool {
        let Some((start, end)) = tab.selection_offsets() else {
            return false;
        };
        let text = tab.current_text();
        let Some(selection) = textstats::selection_stats(&text, start, end) else {
            return false;
        };
        let lines = selection.line_range();
        if lines.start() == lines.end() {
            return false;
        }
        self.apply_indentation_for(tab, &text, operation, Some(lines));
        tab.editor_view
            .scroll_mark_onscreen(&tab.editor_buffer.get_insert());
        true
    }

    pub(super) fn convert_line_endings(&self, target: LineEnding) {
        let tab = self.active_tab();
        if tab.diff_active() {
            return;
        }

        tab.editor_view.grab_focus();

        if tab.flags.read_only.get() {
            self.toast(
                ToastKind::Warning,
                "This document is read-only, so its line endings cannot be converted",
            );
            return;
        }

        let text = tab.current_text();
        let converted = eol::convert_line_endings(&text, target);
        if converted == text {
            if textlines::has_break(&text) {
                self.toast(
                    ToastKind::Info,
                    &format!("Line endings are already {}", target.label()),
                );
            } else {
                self.toast(
                    ToastKind::Info,
                    "The document has no line breaks to convert",
                );
            }
            return;
        }

        let buffer = &tab.editor_buffer;
        let cursor = buffer.iter_at_offset(buffer.cursor_position());
        let (line, column) = (cursor.line(), cursor.line_offset());

        tab.doc.borrow_mut().set_line_ending(target);
        tab.begin_editor_action();
        let mut start = buffer.start_iter();
        let mut end = buffer.end_iter();
        buffer.delete(&mut start, &mut end);
        buffer.insert(&mut start, &converted);
        let restored = buffer
            .iter_at_line_offset(line, column)
            .unwrap_or_else(|| buffer.end_iter());
        buffer.place_cursor(&restored);
        buffer.end_user_action();
        tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
        self.toast(
            ToastKind::Success,
            &format!("Converted line endings to {}", target.label()),
        );
    }

    pub(super) fn edit_indentation(&self, operation: IndentOperation) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.flags.read_only.get() {
            return;
        }

        let text = tab.current_text();
        self.apply_indentation_for(&tab, &text, operation, target_lines_for(&tab, &text));
    }

    fn apply_indentation_for(
        &self,
        tab: &DocumentTab,
        text: &str,
        operation: IndentOperation,
        lines: Option<RangeInclusive<usize>>,
    ) {
        let behavior = self.behavior.borrow().clone();
        let style = behavior.indentation_character;
        let changes = match indent::plan(
            text,
            operation,
            lines,
            style,
            behavior.spaces_per_indent as usize,
        ) {
            Ok(changes) => changes,
            Err(err) => {
                self.toast(ToastKind::Warning, &err.message(operation));
                return;
            }
        };
        if changes.is_empty() {
            return;
        }

        let buffer = &tab.editor_buffer;
        tab.begin_editor_action();
        for change in &changes {
            let Some(mut start) = buffer.iter_at_line(change.line as i32) else {
                continue;
            };
            if change.new > change.old {
                buffer.insert(
                    &mut start,
                    &change.style.unit().repeat(change.new - change.old),
                );
            } else {
                let mut end = start;
                end.forward_chars((change.old - change.new) as i32);
                buffer.delete(&mut start, &mut end);
            }
        }
        buffer.end_user_action();
    }

    pub(super) fn trim_leading_whitespace(&self) {
        self.trim_whitespace(TrimSide::Leading);
    }

    pub(super) fn trim_trailing_whitespace(&self) {
        self.trim_whitespace(TrimSide::Trailing);
    }

    fn trim_whitespace(&self, side: TrimSide) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.flags.read_only.get() {
            return;
        }

        let text = tab.current_text();
        let lines = target_lines_for(&tab, &text);
        let changes = match side {
            TrimSide::Leading => whitespace::trim_leading_plan(&text, lines),
            TrimSide::Trailing => whitespace::trim_trailing_plan(&text, lines),
        };
        if changes.is_empty() {
            let message = match side {
                TrimSide::Leading => "No leading whitespace to remove",
                TrimSide::Trailing => "No trailing whitespace to remove",
            };
            self.toast(ToastKind::Info, message);
            return;
        }
        let removed: usize = changes.iter().map(|change| change.len).sum();
        apply_trim_changes_for(&tab, &changes);

        let side_name = match side {
            TrimSide::Leading => "leading",
            TrimSide::Trailing => "trailing",
        };
        let message = if removed == 1 {
            format!("1 {side_name} whitespace character was removed")
        } else {
            format!(
                "{} {side_name} whitespace characters were removed",
                textstats::format_thousands(removed)
            )
        };
        self.toast(ToastKind::Success, &message);
    }

    pub(super) fn trim_blank_lines_remove(&self) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.flags.read_only.get() {
            return;
        }

        let text = tab.current_text();
        let lines = whitespace::blank_line_remove_plan(&text, target_lines_for(&tab, &text));
        if lines.is_empty() {
            self.toast(ToastKind::Info, "No blank lines to remove");
            return;
        }
        let count = lines.len();

        let buffer = &tab.editor_buffer;
        tab.begin_editor_action();
        for line in lines.iter().rev() {
            let Some(mut start) = buffer.iter_at_line(*line as i32) else {
                continue;
            };
            let mut end = buffer
                .iter_at_line(*line as i32 + 1)
                .unwrap_or_else(|| buffer.end_iter());
            buffer.delete(&mut start, &mut end);
        }
        buffer.end_user_action();

        let message = if count == 1 {
            "1 blank line was removed".to_string()
        } else {
            format!(
                "{} blank lines were removed",
                textstats::format_thousands(count)
            )
        };
        self.toast(ToastKind::Success, &message);
    }

    pub(super) fn trim_blank_lines_strip(&self) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.flags.read_only.get() {
            return;
        }

        let text = tab.current_text();
        let changes = whitespace::blank_line_strip_plan(&text, target_lines_for(&tab, &text));
        if changes.is_empty() {
            self.toast(ToastKind::Info, "No blank lines to strip");
            return;
        }
        let lines = changes.len();
        let characters: usize = changes.iter().map(|change| change.len).sum();
        apply_trim_changes_for(&tab, &changes);

        let character_text = if characters == 1 {
            "whitespace character"
        } else {
            "whitespace characters"
        };
        let message = if lines == 1 {
            format!(
                "1 blank line was stripped of {} {character_text}",
                textstats::format_thousands(characters)
            )
        } else {
            format!(
                "{} blank lines were stripped of {} {character_text}",
                textstats::format_thousands(lines),
                textstats::format_thousands(characters)
            )
        };
        self.toast(ToastKind::Success, &message);
    }

    pub(super) fn update_context_menu_actions(&self) {
        let tab = self.active_tab();
        let selected = tab.selection_offsets();
        let (has_leading, has_trailing, has_blank_remove, has_blank_strip) =
            tab.status_state.measure(
                || tab.buffer_text(),
                |text, stats| match selected {
                    Some((start, end)) => textstats::selection_stats(text, start, end).map_or(
                        (false, false, false, false),
                        |selection| {
                            let lines = selection.line_range();
                            (
                                whitespace::has_leading_in(text, Some(lines.clone())),
                                whitespace::has_trailing_in(text, Some(lines.clone())),
                                whitespace::has_blank_line_remove(text, Some(lines.clone())),
                                whitespace::has_blank_line_strip(text, Some(lines)),
                            )
                        },
                    ),
                    None => (
                        whitespace::has_leading_in(text, None),
                        stats.has_trailing_whitespace,
                        whitespace::has_blank_line_remove(text, None),
                        whitespace::has_blank_line_strip(text, None),
                    ),
                },
            );
        let editable = !tab.diff_active() && !tab.markdown_active() && !tab.flags.read_only.get();
        let leading = has_leading && editable;
        let trailing = has_trailing && editable;
        let blank_remove = has_blank_remove && editable;
        let blank_strip = has_blank_strip && editable;
        let can_change_case = editable && tab.editor_buffer.char_count() > 0;
        let can_sort = editable && tab.editor_buffer.line_count() >= 2;
        for (name, enabled) in [
            ("trim-leading-whitespace", leading),
            ("trim-trailing-whitespace", trailing),
            ("trim-blank-lines-remove", blank_remove),
            ("trim-blank-lines-strip", blank_strip),
            (
                "trim-whitespace-menu",
                leading || trailing || blank_remove || blank_strip,
            ),
            ("change-case-upper", can_change_case),
            ("change-case-lower", can_change_case),
            ("change-case-toggle", can_change_case),
            ("change-case-title", can_change_case),
            ("change-case-menu", can_change_case),
            ("unwrap-lines", can_change_case),
            ("wrap-lines-menu", can_change_case),
            ("sort-ascending", can_sort),
            ("sort-descending", can_sort),
            ("sort-case-sensitive-ascending", can_sort),
            ("sort-case-sensitive-descending", can_sort),
            ("sort-natural-ascending", can_sort),
            ("sort-natural-descending", can_sort),
            ("sort-reverse", can_sort),
            ("sort-remove-duplicates", can_sort),
            ("sort-menu", can_sort),
            ("insert-menu", editable),
            ("format-menu", editable),
        ] {
            self.set_action_enabled(name, enabled);
        }
        let width = self.wrap_max_width.get();
        for row in [
            &tab.wrap_width_row,
            &tab.format_wrap_width_row,
            &tab.wrap_menu_width_row,
        ] {
            row.set_width(width);
            row.root.set_sensitive(can_change_case);
        }
    }

    pub(super) fn apply_wrap_from_row(
        &self,
        row: &super::menus::WrapWidthRow,
        popover: &gtk::PopoverMenu,
    ) {
        let width = row.width();
        self.wrap_max_width.set(width);
        popover.popdown();
        self.wrap_lines_at(width);
    }

    pub(super) fn wrap_lines_at(&self, max_width: u32) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.markdown_active() || tab.flags.read_only.get() {
            return;
        }
        let buffer = &tab.editor_buffer;
        if buffer.char_count() == 0 {
            return;
        }
        let text = tab.current_text();
        let lines = target_lines_for(&tab, &text);
        let had_selection = lines.is_some();
        let tab_width = self.behavior.borrow().clone().tab_width as usize;
        let Some(replacement) = wrap::wrap_lines(&text, lines, max_width as usize, tab_width)
        else {
            self.toast(ToastKind::Info, "Text is already wrapped");
            return;
        };
        apply_wrap_replacement_for(&tab, &replacement, had_selection);
    }

    pub(super) fn unwrap_lines(&self) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.markdown_active() || tab.flags.read_only.get() {
            return;
        }
        let buffer = &tab.editor_buffer;
        if buffer.char_count() == 0 {
            return;
        }
        let text = tab.current_text();
        let lines = target_lines_for(&tab, &text);
        let had_selection = lines.is_some();
        let Some(replacement) = wrap::unwrap_lines(&text, lines) else {
            self.toast(ToastKind::Info, "No line breaks to unwrap");
            return;
        };
        apply_wrap_replacement_for(&tab, &replacement, had_selection);
    }

    pub(super) fn sort_lines(&self, mode: SortMode) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.markdown_active() || tab.flags.read_only.get() {
            return;
        }
        let buffer = &tab.editor_buffer;
        if buffer.line_count() < 2 {
            return;
        }
        let text = tab.current_text();
        let lines = target_lines_for(&tab, &text);
        let had_selection = lines.is_some();
        let Some(replacement) = sort::sort_lines(&text, lines, mode) else {
            let message = match mode {
                SortMode::RemoveDuplicates => "No duplicate lines found",
                SortMode::Reverse => "Lines are unchanged",
                _ => "Lines are already sorted",
            };
            self.toast(ToastKind::Info, message);
            return;
        };
        apply_char_replacement_for(
            &tab,
            replacement.start_char,
            replacement.end_char,
            &replacement.replacement,
            had_selection,
        );
        if mode == SortMode::RemoveDuplicates {
            let n = replacement.removed_duplicates;
            let noun = if n == 1 {
                "duplicate line was"
            } else {
                "duplicate lines were"
            };
            self.toast(ToastKind::Success, &format!("{n} {noun} removed"));
        }
    }

    pub(super) fn change_case(&self, case_type: sourceview5::ChangeCaseType) {
        let tab = self.active_tab();
        if tab.diff_active() || tab.markdown_active() || tab.flags.read_only.get() {
            return;
        }
        let buffer = &tab.editor_buffer;
        if buffer.char_count() == 0 {
            return;
        }
        let selection = buffer.selection_bounds();
        let (mut start, mut end, had_selection) = match selection {
            Some((start, end)) => (start, end, true),
            None => (buffer.start_iter(), buffer.end_iter(), false),
        };
        let cursor_offset = buffer.cursor_position();
        let start_offset = start.offset();
        let old_len = end.offset() - start_offset;
        let before_chars = buffer.char_count();
        tab.begin_editor_action();
        buffer.change_case(case_type, &mut start, &mut end);
        if had_selection {
            let new_len = old_len + (buffer.char_count() - before_chars);
            let new_start = buffer.iter_at_offset(start_offset);
            let new_end = buffer.iter_at_offset(start_offset + new_len);
            buffer.select_range(&new_start, &new_end);
        } else {
            let restored = buffer.iter_at_offset(cursor_offset.min(buffer.char_count()));
            buffer.place_cursor(&restored);
        }
        buffer.end_user_action();
    }

    fn find_whitespace_issue(&self, find: WhitespaceFind, forward: bool) {
        let tab = self.active_tab();
        self.find_whitespace_issue_for(&tab, find, forward);
    }

    fn find_whitespace_issue_for(&self, tab: &DocumentTab, find: WhitespaceFind, forward: bool) {
        if tab.diff_active() || tab.markdown_active() || tab.process_log_active() {
            return;
        }

        let text = tab.current_text();
        let from = tab.selection_offsets().map_or_else(
            || tab.editor_buffer.cursor_position().max(0) as usize,
            |(start, end)| if forward { end } else { start },
        );
        let range = match (find, forward) {
            (WhitespaceFind::MixedIndentation, true) => whitespace::next_mixed(&text, from, true),
            (WhitespaceFind::MixedIndentation, false) => whitespace::prev_mixed(&text, from, true),
            (WhitespaceFind::MixedWhitespace, true) => whitespace::next_mixed(&text, from, false),
            (WhitespaceFind::MixedWhitespace, false) => whitespace::prev_mixed(&text, from, false),
            (WhitespaceFind::Blank, true) => whitespace::next_non_empty_blank(&text, from),
            (WhitespaceFind::Blank, false) => whitespace::prev_non_empty_blank(&text, from),
            (WhitespaceFind::Trailing, true) => whitespace::next_trailing(&text, from),
            (WhitespaceFind::Trailing, false) => whitespace::prev_trailing(&text, from),
        };
        let Some(range) = range else {
            return;
        };

        let buffer = &tab.editor_buffer;
        let start = buffer.iter_at_offset(range.start as i32);
        let end = buffer.iter_at_offset(range.end as i32);
        if forward {
            buffer.select_range(&end, &start);
        } else {
            buffer.select_range(&start, &end);
        }
        tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
        tab.editor_view.grab_focus();
    }

    fn select_current_whitespace_issue_for(&self, tab: &DocumentTab, forward: bool) {
        if let Some(find) = tab.status.current_whitespace_find() {
            self.find_whitespace_issue_for(tab, find, forward);
        }
    }

    fn can_insert_text_for(&self, tab: &DocumentTab) -> bool {
        if tab.diff_active() {
            return false;
        }
        if tab.flags.read_only.get() {
            self.toast(
                ToastKind::Warning,
                "This document is read-only, so text cannot be inserted",
            );
            return false;
        }
        true
    }

    fn insert_initial_folder(&self, tab: &DocumentTab) -> Option<PathBuf> {
        tab.canonical_path()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .or_else(|| self.explorer.root_folder())
    }

    fn finish_insert_dialog(
        this: &Rc<Self>,
        tab: &Rc<DocumentTab>,
        result: Option<PathBuf>,
        apply: impl FnOnce(&Rc<Self>, &Rc<DocumentTab>, &Path),
    ) {
        if let Some(path) = result {
            apply(this, tab, &path);
        } else if this.is_active_tab(tab) {
            tab.editor_view.grab_focus();
        }
    }

    fn request_insert_symbol(self: &Rc<Self>) {
        let tab = self.active_tab();
        if !self.can_insert_text_for(&tab) {
            return;
        }
        let tab_id = tab.id;
        let weak = Rc::downgrade(self);
        insert_symbol_dialog::choose(&self.window, move |symbol| {
            if let Some(this) = weak.upgrade()
                && let Some(tab) = this.tab_by_id(tab_id)
                && this.can_insert_text_for(&tab)
            {
                insert_text_like_paste_for(&tab, symbol.encode_utf8(&mut [0; 4]));
            }
        });
    }

    pub(super) fn request_insert_path(self: &Rc<Self>) {
        let tab = self.active_tab();
        if !self.can_insert_text_for(&tab) {
            return;
        }
        let request = crate::ui::file_chooser_dialog::ChooserRequest::open_file("Insert File Path")
            .initial_folder(self.insert_initial_folder(&tab))
            .context_folders(self.chooser_context_folders())
            .show_recent_folders(self.behavior.borrow().clone().remember_recent);
        let this = self.clone();
        crate::ui::file_chooser_dialog::choose_file(&self.window, request, move |result| {
            Self::finish_insert_dialog(&this, &tab, result, |this, tab, p| {
                this.insert_path_for(tab, p)
            })
        });
    }

    pub(super) fn request_insert_folder_path(self: &Rc<Self>) {
        let tab = self.active_tab();
        if !self.can_insert_text_for(&tab) {
            return;
        }
        let request =
            crate::ui::file_chooser_dialog::ChooserRequest::select_folder("Insert Directory Path")
                .initial_folder(self.insert_initial_folder(&tab))
                .context_folders(self.chooser_context_folders())
                .show_recent_folders(self.behavior.borrow().clone().remember_recent);
        let this = self.clone();
        crate::ui::file_chooser_dialog::choose_folder(&self.window, request, move |result| {
            Self::finish_insert_dialog(&this, &tab, result, |this, tab, p| {
                this.insert_path_for(tab, p)
            })
        });
    }

    pub(super) fn request_insert_file(self: &Rc<Self>) {
        let tab = self.active_tab();
        if !self.can_insert_text_for(&tab) {
            return;
        }
        let request =
            crate::ui::file_chooser_dialog::ChooserRequest::open_file("Add Text from File")
                .initial_folder(self.insert_initial_folder(&tab))
                .context_folders(self.chooser_context_folders())
                .show_recent_folders(self.behavior.borrow().clone().remember_recent);
        let this = self.clone();
        crate::ui::file_chooser_dialog::choose_file(&self.window, request, move |result| {
            Self::finish_insert_dialog(&this, &tab, result, |this, tab, p| {
                this.insert_file_checked_for(tab, p)
            })
        });
    }

    fn insert_file_checked_for(self: &Rc<Self>, tab: &Rc<DocumentTab>, path: &Path) {
        if !self.can_insert_text_for(tab) {
            return;
        }
        let bytes = match insert::inspect(path) {
            Ok(bytes) => bytes,
            Err(err) => {
                self.show_error("Could not insert file", &err.to_string());
                return;
            }
        };
        if !insert::needs_confirmation(bytes) {
            self.insert_file_for(tab, path);
            return;
        }

        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("The file")
            .to_string();
        let this = self.clone();
        let tab = tab.clone();
        let path = path.to_path_buf();
        dialogs::ask(
            &self.window,
            "Insert a large file?",
            &format!(
                "{name} is {} bytes. Inserting it may make the editor slow.",
                textstats::format_thousands(bytes as usize)
            ),
            &[
                Response::new("cancel", "Cancel"),
                Response::suggested("insert", "Insert"),
            ],
            "cancel",
            "cancel",
            move |response| {
                if response == "insert" {
                    this.insert_file_for(&tab, &path);
                }
            },
        );
    }

    #[cfg(test)]
    pub(super) fn insert_file(&self, path: &Path) {
        let tab = self.active_tab();
        self.insert_file_for(&tab, path);
    }

    fn insert_file_for(&self, tab: &DocumentTab, path: &Path) {
        if !self.can_insert_text_for(tab) {
            return;
        }

        let loaded = match insert::load(path) {
            Ok(text) => text,
            Err(
                err @ (InsertError::NotAFile | InsertError::TooLarge { .. } | InsertError::Read(_)),
            ) => {
                self.show_error("Could not insert file", &err.to_string());
                return;
            }
        };
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        if loaded.is_empty() {
            tab.editor_view.grab_focus();
            self.toast(
                ToastKind::Info,
                &format!("{name} is empty, so nothing was inserted"),
            );
            return;
        }

        let text = insert::match_line_endings(&loaded, &tab.current_text());
        tab.flags
            .with_inserted_line_endings(|| insert_text_like_paste_for(tab, &text));
        self.toast(ToastKind::Success, &format!("Inserted {name}"));
    }

    #[cfg(test)]
    pub(super) fn insert_path(&self, path: &Path) {
        let tab = self.active_tab();
        self.insert_path_for(&tab, path);
    }

    fn insert_path_for(&self, tab: &DocumentTab, path: &Path) {
        if !self.can_insert_text_for(tab) {
            return;
        }
        insert_text_like_paste_for(tab, &path.display().to_string());
    }
}

fn target_lines_for(tab: &DocumentTab, text: &str) -> Option<RangeInclusive<usize>> {
    tab.selection_offsets()
        .and_then(|(start, end)| textstats::selection_stats(text, start, end))
        .map(|selection| selection.line_range())
}

fn apply_wrap_replacement_for(
    tab: &DocumentTab,
    replacement: &wrap::WrapReplacement,
    had_selection: bool,
) {
    apply_char_replacement_for(
        tab,
        replacement.start_char,
        replacement.end_char,
        &replacement.replacement,
        had_selection,
    );
}

fn apply_char_replacement_for(
    tab: &DocumentTab,
    start_char: usize,
    end_char: usize,
    replacement: &str,
    had_selection: bool,
) {
    let buffer = &tab.editor_buffer;
    let cursor_offset = buffer.cursor_position();
    tab.begin_editor_action();
    let mut start = buffer.iter_at_offset(start_char as i32);
    let mut end = buffer.iter_at_offset(end_char as i32);
    buffer.delete(&mut start, &mut end);
    let prev_keep = tab.flags.keep_inserted_line_endings.replace(true);
    buffer.insert(&mut start, replacement);
    tab.flags.keep_inserted_line_endings.set(prev_keep);
    if had_selection {
        let new_start = buffer.iter_at_offset(start_char as i32);
        let new_end = buffer.iter_at_offset((start_char + replacement.chars().count()) as i32);
        buffer.select_range(&new_start, &new_end);
    } else {
        let restored = buffer.iter_at_offset(cursor_offset.min(buffer.char_count()));
        buffer.place_cursor(&restored);
    }
    buffer.end_user_action();
}

fn apply_trim_changes_for(tab: &DocumentTab, changes: &[whitespace::TrimChange]) {
    let buffer = &tab.editor_buffer;
    tab.begin_editor_action();
    for change in changes.iter().rev() {
        let Some(mut start) = buffer.iter_at_line_offset(change.line as i32, change.start as i32)
        else {
            continue;
        };
        let mut end = start;
        end.forward_chars(change.len as i32);
        buffer.delete(&mut start, &mut end);
    }
    buffer.end_user_action();
}

fn insert_text_like_paste_for(tab: &DocumentTab, text: &str) {
    let buffer = &tab.editor_buffer;
    let insert_mark = {
        tab.begin_editor_action();
        buffer.delete_selection(true, true);
        let insert_mark = buffer.get_insert();
        let start_offset = buffer.iter_at_mark(&insert_mark).offset();
        buffer.insert_at_cursor(text);

        let start = buffer.iter_at_offset(start_offset);
        let end = buffer.iter_at_mark(&insert_mark);
        buffer.select_range(&end, &start);
        buffer.end_user_action();
        insert_mark
    };

    tab.editor_view.scroll_mark_onscreen(&insert_mark);
    tab.editor_view.grab_focus();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum F12Action {
    NextMisspelled,
    PreviousMisspelled,
    EditPersonalDictionary,
}

fn f12_action(key: gdk::Key, state: gdk::ModifierType) -> Option<F12Action> {
    f12_action_with_mask(key, state, gtk::accelerator_get_default_mod_mask())
}

fn f12_action_with_mask(
    key: gdk::Key,
    state: gdk::ModifierType,
    mask: gdk::ModifierType,
) -> Option<F12Action> {
    if key != gdk::Key::F12 {
        return None;
    }
    let mods = state & mask;
    if mods.is_empty() {
        Some(F12Action::NextMisspelled)
    } else if mods == gdk::ModifierType::SHIFT_MASK {
        Some(F12Action::PreviousMisspelled)
    } else if mods == gdk::ModifierType::CONTROL_MASK {
        Some(F12Action::EditPersonalDictionary)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutoIndentInsert {
    Indent(usize),
    BreakOnly,
    Other,
}

fn auto_indent_insert_len(text: &str) -> AutoIndentInsert {
    let suffix = match text.rfind(['\n', '\r', '\u{2029}']) {
        Some(idx) => {
            let Some(ch) = text[idx..].chars().next() else {
                return AutoIndentInsert::Other;
            };
            let rest = &text[idx + ch.len_utf8()..];
            if rest.is_empty() {
                return AutoIndentInsert::BreakOnly;
            }
            rest
        }
        None => text,
    };
    if !suffix.is_empty() && suffix.bytes().all(|b| b == b' ' || b == b'\t') {
        AutoIndentInsert::Indent(suffix.chars().count())
    } else {
        AutoIndentInsert::Other
    }
}

fn advance_pending_auto_indent(tab: &DocumentTab) -> bool {
    let Some((start, end)) = tab.pending_auto_indent.get() else {
        return false;
    };
    let buffer = &tab.editor_buffer;
    if start >= end || buffer.has_selection() || buffer.cursor_position() != end {
        return false;
    }
    let mut start_iter = buffer.iter_at_offset(start);
    let mut end_iter = buffer.iter_at_offset(end);
    if !start_iter.starts_line() {
        return false;
    }
    let indent = buffer.text(&start_iter, &end_iter, true).to_string();
    if indent.is_empty() || !indent.bytes().all(|b| b == b' ' || b == b'\t') {
        return false;
    }
    let line_break = match tab.doc.borrow().line_ending() {
        LineEnding::CrLf => "\r\n",
        LineEnding::Lf | LineEnding::Mixed => "\n",
    };
    let inserted = format!("{line_break}{indent}");
    let new_start = start + line_break.chars().count() as i32;
    let new_end = new_start + indent.chars().count() as i32;

    tab.awaiting_auto_indent.set(false);
    tab.begin_editor_action();
    buffer.delete(&mut start_iter, &mut end_iter);
    buffer.insert(&mut start_iter, &inserted);
    buffer.end_user_action();
    tab.pending_auto_indent.set(Some((new_start, new_end)));
    tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
    true
}

fn erase_pending_auto_indent(tab: &DocumentTab) -> bool {
    let Some((start, end)) = tab.pending_auto_indent.take() else {
        return false;
    };
    let buffer = &tab.editor_buffer;
    if start >= end || buffer.has_selection() || buffer.cursor_position() != end {
        return false;
    }
    let mut start_iter = buffer.iter_at_offset(start);
    let mut end_iter = buffer.iter_at_offset(end);
    let slice = buffer.text(&start_iter, &end_iter, true);
    if !slice.bytes().all(|b| b == b' ' || b == b'\t') {
        return false;
    }
    tab.begin_editor_action();
    buffer.delete(&mut start_iter, &mut end_iter);
    buffer.end_user_action();
    tab.editor_view.scroll_mark_onscreen(&buffer.get_insert());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_indent_insert_len_classifies_breaks_and_whitespace() {
        assert_eq!(auto_indent_insert_len("\n"), AutoIndentInsert::BreakOnly);
        assert_eq!(auto_indent_insert_len("\r\n"), AutoIndentInsert::BreakOnly);
        assert_eq!(
            auto_indent_insert_len("\n    "),
            AutoIndentInsert::Indent(4)
        );
        assert_eq!(
            auto_indent_insert_len("\r\n\t\t"),
            AutoIndentInsert::Indent(2)
        );
        assert_eq!(auto_indent_insert_len("    "), AutoIndentInsert::Indent(4));
        assert_eq!(auto_indent_insert_len("\n  a"), AutoIndentInsert::Other);
        assert_eq!(auto_indent_insert_len("a"), AutoIndentInsert::Other);
        assert_eq!(auto_indent_insert_len(""), AutoIndentInsert::Other);
    }

    #[test]
    fn f12_action_distinguishes_plain_shift_and_ctrl() {
        let mask = gdk::ModifierType::SHIFT_MASK
            | gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK;
        let lock = gdk::ModifierType::LOCK_MASK;

        assert_eq!(
            f12_action_with_mask(gdk::Key::F12, gdk::ModifierType::empty(), mask),
            Some(F12Action::NextMisspelled)
        );
        assert_eq!(
            f12_action_with_mask(gdk::Key::F12, lock, mask),
            Some(F12Action::NextMisspelled)
        );
        assert_eq!(
            f12_action_with_mask(gdk::Key::F12, gdk::ModifierType::SHIFT_MASK | lock, mask),
            Some(F12Action::PreviousMisspelled)
        );
        assert_eq!(
            f12_action_with_mask(gdk::Key::F12, gdk::ModifierType::CONTROL_MASK | lock, mask),
            Some(F12Action::EditPersonalDictionary)
        );
        assert_eq!(
            f12_action_with_mask(gdk::Key::F12, gdk::ModifierType::ALT_MASK, mask),
            None
        );
        assert_eq!(
            f12_action_with_mask(
                gdk::Key::F12,
                gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK,
                mask
            ),
            None
        );
        assert_eq!(
            f12_action_with_mask(gdk::Key::F11, gdk::ModifierType::CONTROL_MASK, mask),
            None
        );
    }
}
