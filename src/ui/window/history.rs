//! Connect the shared editor history to GtkSourceView's native undo actions.

use std::cell::RefCell;
use std::mem::size_of;
use std::rc::Rc;
use std::time::Instant;

use adw::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::*;

use crate::core::edit_history::{
    Direction, EditGroup, HISTORY_BYTES, HistoryPool, Selection, Splice,
};

use super::tab::DocumentTab;

mod view {
    use sourceview5::subclass::prelude::*;
    use std::cell::OnceCell;

    use super::*;

    #[derive(Default)]
    pub struct EditorView {
        pub(super) step: OnceCell<Box<dyn Fn(Direction)>>,
        pub(super) popup_menu: OnceCell<Box<dyn Fn()>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for EditorView {
        const NAME: &'static str = "BasedEditorView";
        type Type = super::EditorView;
        type ParentType = sourceview5::View;

        fn class_init(class: &mut Self::Class) {
            // Preserve GTK's existing context menu and keyboard bindings.
            for (name, direction) in [
                ("text.undo", Direction::Undo),
                ("text.redo", Direction::Redo),
            ] {
                class.install_action(name, None, move |view, _, _| {
                    if let Some(step) = view.imp().step.get() {
                        step(direction);
                    }
                });
            }
            class.install_action("menu.popup", None, |view, _, _| {
                if let Some(popup) = view.imp().popup_menu.get() {
                    popup();
                }
            });
        }
    }

    impl ObjectImpl for EditorView {}
    impl WidgetImpl for EditorView {}
    impl TextViewImpl for EditorView {}
    impl ViewImpl for EditorView {}
}

glib::wrapper! {
    pub struct EditorView(ObjectSubclass<view::EditorView>)
        @extends sourceview5::View, gtk::TextView, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Scrollable;
}

pub(super) fn editor_view(buffer: &sourceview5::Buffer) -> sourceview5::View {
    glib::Object::builder::<EditorView>()
        .property("buffer", buffer)
        .build()
        .upcast()
}

pub(super) struct EditorHistory {
    pool: Rc<RefCell<HistoryPool>>,
    capture: RefCell<Option<Capture>>,
}

struct Capture {
    before: Selection,
    edits: Vec<Splice>,
    text_bytes: usize,
    overflow: bool,
    user_action: bool,
    typing: bool,
}

impl Capture {
    fn new(buffer: &sourceview5::Buffer, user_action: bool) -> Self {
        Self {
            before: selection(buffer),
            edits: Vec::new(),
            text_bytes: 0,
            overflow: false,
            user_action,
            typing: user_action,
        }
    }

    fn push(&mut self, edit: Splice) {
        if self.overflow {
            return;
        }
        self.text_bytes += edit.text_bytes();
        self.edits.push(edit);
        if self.text_bytes + self.edits.capacity() * size_of::<Splice>() > HISTORY_BYTES {
            self.overflow = true;
            self.edits = Vec::new();
        }
    }
}

impl EditorHistory {
    pub(super) fn new(pool: Rc<RefCell<HistoryPool>>) -> Self {
        Self {
            pool,
            capture: RefCell::new(None),
        }
    }

    pub(super) fn clear(&self, id: u64) {
        self.capture.borrow_mut().take();
        self.pool.borrow_mut().clear(id);
    }
}

pub(super) fn connect(tab: &Rc<DocumentTab>) {
    let buffer = &tab.editor_buffer;
    let view = tab.editor_view.downcast_ref::<EditorView>().unwrap();
    let weak = Rc::downgrade(tab);
    let _ = view.imp().step.set(Box::new(move |direction| {
        if let Some(tab) = weak.upgrade() {
            tab.step_editor_history(direction);
        }
    }));
    let weak = Rc::downgrade(tab);
    let _ = view.imp().popup_menu.set(Box::new(move || {
        if let Some(tab) = weak.upgrade() {
            tab.popup_context_menu(None);
        }
    }));

    let weak = Rc::downgrade(tab);
    buffer.connect_begin_user_action(move |buffer| {
        if let Some(tab) = weak.upgrade()
            && tab.captures_editor_edits()
        {
            *tab.history.capture.borrow_mut() = Some(Capture::new(buffer, true));
        }
    });
    let weak = Rc::downgrade(tab);
    buffer.connect_end_user_action(move |_| {
        if let Some(tab) = weak.upgrade()
            && tab.captures_editor_edits()
        {
            tab.finish_editor_group();
        }
    });

    // Installed after the insert filter: a rewritten insertion stops the
    // original emission and only the nested, normalized insertion reaches us.
    let weak = Rc::downgrade(tab);
    buffer.connect_insert_text(move |_, at, text| {
        if let Some(tab) = weak.upgrade()
            && tab.captures_editor_edits()
            && !text.is_empty()
        {
            tab.capture_editor_edit(Splice {
                offset: at.offset(),
                removed: String::new(),
                inserted: text.to_owned(),
            });
        }
    });
    let weak = Rc::downgrade(tab);
    buffer.connect_delete_range(move |buffer, start, end| {
        if let Some(tab) = weak.upgrade()
            && tab.captures_editor_edits()
            && start != end
        {
            let offset = start.offset().min(end.offset());
            let removed = buffer.text(start, end, true).to_string();
            tab.capture_editor_edit(Splice {
                offset,
                removed,
                inserted: String::new(),
            });
        }
    });
    for signal in ["insert-text", "delete-range"] {
        let weak = Rc::downgrade(tab);
        buffer.connect_local(signal, true, move |_| {
            if let Some(tab) = weak.upgrade()
                && tab.captures_editor_edits()
                && tab
                    .history
                    .capture
                    .borrow()
                    .as_ref()
                    .is_some_and(|capture| !capture.user_action)
            {
                tab.finish_editor_group();
            }
            None
        });
    }

    let weak = Rc::downgrade(tab);
    buffer.connect_mark_set(move |buffer, _, mark| {
        if let Some(tab) = weak.upgrade()
            && tab.captures_editor_edits()
            && tab.history.capture.borrow().is_none()
            && (*mark == buffer.get_insert() || *mark == buffer.selection_bound())
        {
            tab.break_editor_group();
        }
    });
    // GtkTextView 4.18 connects its undo/redo action updates to every buffer
    // property notification (not just can-undo/can-redo). Those handlers run
    // before ours, so re-sync our custom history actions after every buffer
    // notification to keep cursor/selection updates from disabling them.
    let weak = Rc::downgrade(tab);
    buffer.connect_notify_local(None, move |_, _| {
        if let Some(tab) = weak.upgrade() {
            tab.sync_editor_history_actions();
        }
    });
    let weak = Rc::downgrade(tab);
    view.connect_paste_clipboard(move |_| {
        if let Some(tab) = weak.upgrade() {
            tab.break_editor_group();
        }
    });
    let weak = Rc::downgrade(tab);
    buffer.connect_paste_done(move |_, _| {
        if let Some(tab) = weak.upgrade() {
            tab.break_editor_group();
        }
    });
    let weak = Rc::downgrade(tab);
    view.connect_has_focus_notify(move |view| {
        if let Some(tab) = weak.upgrade() {
            if view.has_focus() {
                tab.sync_editor_history_actions();
            } else {
                tab.break_editor_group();
            }
        }
    });
    let weak = Rc::downgrade(tab);
    view.connect_editable_notify(move |_| {
        if let Some(tab) = weak.upgrade() {
            tab.break_editor_group();
            tab.sync_editor_history_actions();
        }
    });
    tab.sync_editor_history_actions();
}

fn selection(buffer: &sourceview5::Buffer) -> Selection {
    Selection {
        cursor: buffer.cursor_position(),
        anchor: buffer.iter_at_mark(&buffer.selection_bound()).offset(),
    }
}

impl DocumentTab {
    fn captures_editor_edits(&self) -> bool {
        !self.flags.is_loading() && !self.flags.in_undo_redo.get()
    }

    fn capture_editor_edit(&self, edit: Splice) {
        self.history
            .capture
            .borrow_mut()
            .get_or_insert_with(|| Capture::new(&self.editor_buffer, false))
            .push(edit);
    }

    fn finish_editor_group(&self) {
        let Some(capture) = self.history.capture.borrow_mut().take() else {
            return;
        };
        if capture.overflow {
            self.history.clear(self.id);
        } else {
            self.history.pool.borrow_mut().record(
                self.id,
                EditGroup {
                    before: capture.before,
                    after: selection(&self.editor_buffer),
                    edits: capture.edits,
                },
                capture.typing,
                Instant::now(),
            );
        }
        self.sync_editor_history_actions();
    }

    /// Start an explicit editor command; it is never merged with typing.
    pub(super) fn begin_editor_action(&self) {
        self.editor_buffer.begin_user_action();
        if let Some(capture) = self.history.capture.borrow_mut().as_mut() {
            capture.typing = false;
        }
    }

    pub(super) fn break_editor_group(&self) {
        self.history.pool.borrow_mut().break_group(self.id);
    }

    pub(super) fn sync_editor_history_actions(&self) {
        let (undo, redo) = self.editor_history_availability();
        let editable = self.editor_view.is_editable() && !self.diff_active();
        self.editor_view
            .action_set_enabled("text.undo", undo && editable);
        self.editor_view
            .action_set_enabled("text.redo", redo && editable);
    }

    pub(super) fn editor_history_availability(&self) -> (bool, bool) {
        self.history.pool.borrow().availability(self.id)
    }

    fn step_editor_history(&self, direction: Direction) {
        if !self.editor_view.is_editable()
            || self.diff_active()
            || !self.captures_editor_edits()
            || self.history.capture.borrow().is_some()
        {
            return;
        }
        let group = self.history.pool.borrow_mut().step(self.id, direction);
        let Some(group) = group else {
            self.sync_editor_history_actions();
            return;
        };
        let buffer = &self.editor_buffer;
        self.flags.with_undo_redo(|| {
            buffer.begin_user_action();
            let cursor = match direction {
                Direction::Undo => {
                    for edit in group.edits.iter().rev() {
                        apply(buffer, edit.offset, &edit.inserted, &edit.removed);
                    }
                    group.before
                }
                Direction::Redo => {
                    for edit in &group.edits {
                        apply(buffer, edit.offset, &edit.removed, &edit.inserted);
                    }
                    group.after
                }
            };
            buffer.select_range(
                &buffer.iter_at_offset(cursor.cursor),
                &buffer.iter_at_offset(cursor.anchor),
            );
            buffer.end_user_action();
        });
        let ending = crate::core::textstats::detect_line_ending(&self.buffer_text());
        self.doc.borrow_mut().set_line_ending(ending);
        self.editor_view.scroll_mark_onscreen(&buffer.get_insert());
        self.sync_editor_history_actions();
    }
}

fn apply(buffer: &sourceview5::Buffer, offset: i32, remove: &str, insert: &str) {
    let mut at = buffer.iter_at_offset(offset);
    if !remove.is_empty() {
        let mut end = buffer.iter_at_offset(offset + remove.chars().count() as i32);
        buffer.delete(&mut at, &mut end);
    }
    if !insert.is_empty() {
        buffer.insert(&mut at, insert);
    }
}
