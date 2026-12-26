# Development

See [`design.md`](design.md) for the product design and [`usage.md`](usage.md)
for user-facing behaviour.

## Requirements

- Rust 1.92 or newer, installed with rustup. Debian trixie’s `apt` Rust is
  1.85; the GTK bindings and edition-2024 let-chains need a newer toolchain.
- GTK 4.18+, libadwaita 1.7+, GtkSourceView 5.16+ and libspelling 0.4+
  development packages. Ubuntu 24.04 is too old. Context-menu spelling
  suggestions need installed system dictionaries (for example
  `hunspell-en-us` for English; the smoke test expects `en_US`).
- On Debian 13:

```sh
sudo apt install build-essential pkg-config \
  libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev libspelling-1-dev
```

## Architecture

```
src/
  core/
    appearance.rs       validated, app-written content font preferences
    behavior.rs         editing, session restoration, spell check language and scratchpad autosave preferences
    cli.rs              CLI argument resolution (against caller cwd) and `--compare` / `--wait` validation
    themes.rs           owned metadata, user descriptors, discovery and saved choice
    diff.rs             line splitting, hunk computation, word spans,
                        hunk application, accept-all invariant, diff deadline
    document.rs         live path, saved text and character count, mtime,
                        preferred line ending, size/NUL-refusing reads,
                        save-size limit, rename
    baseline_batch.rs   recursive batch baseline candidate scan, selection
                        tree model and non-overwriting writer
    baseline_store.rs   canonical path mapping, private atomic writes, scan,
                        link (move/copy) and baseline move
    tab_history.rs      bounded, session-only branching tab-visit history
    undo.rs             generic bounded in-memory undo stack (`UndoStack<T>`)
    edit_history.rs     reversible editor edit groups and shared RAM budget
    textstats.rs        status-bar numbers: byte and character counts, line count,
                        line-ending style, trailing-whitespace and non-empty
                        blank-line flags, cursor line/column/byte position,
                        selection size, thousands separators
    elapsed.rs          last-edit status text and its refresh schedule
    textlines.rs        GTK-compatible line breaks, splitting and byte offsets
    eol.rs              line-ending conversion (LF / CRLF, including lone CR/U+2029)
    file_chooser.rs     custom file/folder chooser listing, sorting, filtering,
                        Places discovery, navigation history and persisted prefs
    find_in_files.rs    optionally recursive UTF-8 literal search with glob filters,
                        cancellable matching and bounded hit previews
    folder_compare/
      mod.rs            GTK-free recursive folder comparison scanner, symlink
                        and cycle rules, nested-root exclusion, roll-ups,
                        staleness snapshot check, pair refresh/swap, and
                        public re-exports
      summary.rs        row summary cards, recursive folder counting, and
                        side-action eligibility helpers
      replace.rs        safe one-sided copying and transactional file ↔ folder
                        replacement
    review_target.rs    ReviewTarget::{Baseline, FilePair} commit/swap rules
                        and parameterized DiffPage toolbar wording
    indent.rs           per-line space/tab indentation edits:
                        increase, decrease, double, halve and keyboard variants
    whitespace.rs       leading/trailing ASCII space/tab detection, non-empty
                        blank-line detection, the next wrapped trailing or
                        blank-line run, leading/trailing trim plans, and
                        blank-line remove/strip plans
    workspace.rs        tab workspace model: open tab IDs, active selection,
                        checked canonical-path uniqueness (`set_path`,
                        transactional `set_paths`), open-path decisions, and
                        GTK-free `TabModeState` / `TabCapabilities`
    wrap.rs             plain-text paragraph hard-wrapping and unwrapping with
                        indentation, tab-width measurement, and EOL preservation
    inline.rs           byte-exact word, line-ending and fallback change units,
                        with the same diff deadline as `diff.rs`
    insert.rs           preparing a file's text for insertion: size limits,
                        BOM, line-ending matching
    markdown.rs         GTK-free Markdown parser (CommonMark + GFM tables,
                        strikethrough, task lists) for Markdown Preview
    orphan_folders.rs   compacted virtual folder tree derived from orphaned
                        baseline paths, recursive counts and filter reconciliation
    pending.rs          PendingAction, CloseState, WindowCloseCommand, SaveRoute and
                        ExternalCheck: save/close workflow decisions
    process.rs          shared bubblewrap sandbox command builder and process-group helpers
    process_stream.rs   streaming process runner, ANSI/UTF-8 sanitizer and 16 MiB head-trimming
    recent.rs           bounded recent-document paths, line state and lazy
                        existence pruning
    recent_comparisons.rs bounded recent file/folder comparison pairs and lazy
                        existence/kind pruning
    relink.rs           ranking of baselines that could be linked
    rename.rs           shared no-replace move planning and execution, including
                         baseline outcomes and cross-filesystem copy timestamps
    scratchpads.rs      fixed color slots, private checkpoints and journal compaction
    scratchpads/journal.rs  bounded UTF-8 edit records and crash recovery
    spelling.rs         trimmed single-word context-menu selection and bounded suggestions
    script_state.rs     persistent Run Script selection, per-script parameter
                        drafts and sandbox overrides (`script-state`)
    scripts.rs          script metadata header parsing, discovery and trust content hashing
    scripts/catalog.rs  bundled script catalog, installation and script/docs directories
    scripts/form.rs     form schema, normalization, rule evaluation and path checks
    scripts/launch_plan.rs  pinned-preset launch planning, trust checks, dependency messages
                        and sandbox/path warning policy
    scripts/rules.rs    bounded, typed expressions for Run Script forms
    scripts/runner.rs   CLI/env invocation building, sandboxed command construction and
                        streaming process-group execution
    session.rs          Diff Mode session: focus, inspection, accept, accept all,
                        reversible baseline undo (64 MiB)
    diff/undo.rs        exact inverse of diff updates for Review Changes undo
    session_layout.rs   ordered tab identities and sidebar layout, private persistence
    sort.rs             line sorting (case-insensitive, case-sensitive, natural),
                        reversing, and exact duplicate removal with slot EOL
                        preservation
    fsutil.rs           atomic replacement, private baseline writes, no-replace
                        moves, bounded UTF-8 reads and path helpers
  ui/
    window.rs           singleton main window: shared chrome, TabBar/TabView,
                        Explorer integration and tab lifecycle
    window/
      tab.rs            DocumentTab: per-tab editor, context-menu spelling,
                        search bar, status bar, document/baseline state and
                        lazy DiffPage
      clipboard.rs      header Copy Selected Text button and focused-pane tracking
      editing.rs        insert filter for document line endings, Tab
                        key, indentation editing, trailing-whitespace find and trim,
                        EOL conversion, file insertion, word wrap, spelling
                        suggestion replacement, read-only state
      file_actions.rs   open and reload, including canonical-path deduplication,
                        save with external-change protection, Save As, rename
                        or move, and save/close continuations guarded by
                        `PendingFlow`
      diff_actions.rs   Diff Mode wiring: applies session results to the
                        baseline store and the UI, Diff Mode keys, Create
                        Baseline and Confirm
      folder_compare_actions.rs  Compare Files and Folder Compare tab wiring:
                        unordered pair deduplication, FilePair commits with
                        open-tab conflict checks, Swap Sides, background scans,
                        and adaptive-backoff staleness watcher
      markdown_actions.rs per-tab Markdown Preview mode wiring (`Alt+P`)
                        and link handling
      menus.rs          menu models (including the Open menu), shared menu
                        actions, accelerators and Quit
      tab_switcher.rs   open-tab list in the overflowed tab bar's context menu
      tab_history.rs    tab-visit Back/Forward actions, mouse side buttons, and Alt-revealed overlay
      behavior.rs       apply Behavior and capture/restore the window layout
      scratchpad_actions.rs  scratchpad swatches, tab activation and autosave
      script_actions.rs live streaming and background script launch, tab reuse, Stop/Rerun/Clear controls, pending stderr promotion
      flags.rs          DocumentFlags (dirty, read-only, close, external-change,
                        inserted line endings) and scoped loading guards
      flash.rs          FlashState: generation-guarded temporary label, copy-checkmark
                        and Open-location error flashes
      focus.rs          restore content focus after menus and dialogs close
      search.rs         search bar, Find, Replace and Go to Line
      status.rs         StatusState (measured text, last edit, refresh timer),
                        status bar refresh methods and Alt dot tracking
      theme_keys.rs     hidden Alt+T / Alt+Shift+T theme cycling
      tests.rs          display-dependent GTK window smoke scenarios
    diff_page.rs        persistent full/inspection view pairs, tags, independent
                        scrolling and anchor placement, toolbar and pane headers
    diff_toolbar.rs     GTK-free toolbar state derived from the review session
    explorer.rs         optional, collapsible folder-scoped Folder Sidebar
                        backed by lazy gtk::TreeListModel and gtk::ListView
    file_chooser_dialog.rs custom themed adw::Dialog file and folder chooser
    folder_compare_page.rs Folder Compare flat overview UI: filter menu, copy buttons, aligned
                        columns, progress/cancel bar, and staleness Refresh state
    folder_compare_summary.rs  read-only two-pane summary view for non-text
                        Folder Compare rows with explicit left/right side actions
    gutter_selection.rs whole-line selection from left line-number gutters
    line_numbers.rs     shared line-number gutter renderer for editor and Diff Mode
    markdown_page.rs    read-only Markdown Preview view (`sourceview5::View` +
                        `TextTag`s + embedded GFM table/rule widgets + Find bar)
    app_dialog.rs       Manage App: one dialog with a tab per page
    app_dialog/
      cleanup_dialog.rs shared scaffolding of those tabs (page, rows, confirm flow)
      baselines_tab.rs  Baselines tab: orphan review, folder and path filtering, deletion and linking
      folder_filter_dialog.rs Filter by Folder modal dialog over the virtual orphan folder tree
      appearance_tab.rs theme picker and content font controls
      behavior_tab.rs   editing, session restoration, spell check language and scratchpad autosave controls
      font_controls.rs  staged font editing, global apply and persistence
    about_dialog.rs     About dialog
    create_baselines_dialog.rs Create Baselines modal dialog for batch creation
                        from the Folder Sidebar
    compare_dialog.rs   Compare modal dialog (Ctrl+Alt+C) for choosing file or
                        folder pairs and revisiting recent comparisons
    find_in_files_dialog.rs Find in Files dialog (Ctrl+Shift+F)
    run_script_dialog.rs Run Script dialog (F9) and dynamic parameter form
    run_script_dialog/launch.rs shared launch, cancellation and completion
                         for the dialog and pinned presets
    spelling.rs         on-demand libspelling checker, language list and suggestions
    dialogs.rs          shared AlertDialog builder and response helpers
    status_bar.rs       status bar widget for the editor and the diff panes
    toast.rs            shared toast construction
    theme_catalog.rs    lazy startup and full-catalog scheme loading, isolated managers and diagnostics
    theme_palette.rs    fixed/XML review colours, scheme-derived dirty tint and previews
    theme.rs            applies the current theme at runtime: light/dark
                        appearance, style schemes, stylesheet, content font
                        size, change listeners for diff highlight colors
assets/
  based-dark.xml     embedded built-in GtkSourceView style schemes
  based-light.xml
  based.css          application stylesheet (placeholders filled by theme.rs)
```

The `core` modules, including the Diff Mode session logic, have no GTK
dependency and are unit-tested headlessly. The
primary invariant — accepting every hunk, in any order, leaves the baseline
byte-identical to the live text — is covered by a deterministic property test
with random texts, literal tabs, and CRLF, LF, lone CR and U+2029 endings.

Full diffing and inspection inline refinement each use a one-second time budget. A timed-out diff
is still valid; it may be less minimal, but every hunk range remains usable.
**Accept All** copies the exact live text in one undoable step. The property
test still exercises accepting individual hunks in arbitrary order.

To measure repeated Accept/Undo on a 3.24 MB fixture with sparse and dense
edits, run `cargo test --release --locked gtk_accept_benchmark -- --ignored
--nocapture` in a graphical session. It reports medians for the model operation
and synchronous GTK updates separately; it does not time compositor frames.

## UI & Keyboard Conventions

Dialogs and forms follow a consistent set of keyboard and widget rules across
`src/ui/` (see `src/ui/app_dialog.rs`, `src/ui/run_script_dialog.rs`, and the
shared helpers in `src/ui/mod.rs`):

- **Field and row navigation:** `Tab` / `Shift+Tab` always step through form
  controls in order. `Up` / `Down` move between rows or fields rather than
  trapping focus inside sliders, spin controls, or single-line inputs; in
  multiline text views (`gtk::TextView`), `Up` / `Down` move focus out when
  the caret is on the first or last visual line with no selection.
- **Horizontal traversal and wraparound:** `Left` / `Right` cycle between
  side-by-side controls on the same row (wrapping within multi-control rows)
  while leaving caret movement intact inside text/spin inputs. In horizontal
  action bars containing a text entry (such as Run Script's `paths` widget),
  `Left` at position `0` and `Right` at end-of-text (with no selection) step
  out to the adjacent control.
- **Boundary fallthrough and cycling:** Avoid dead ends when navigating with
  arrow keys. In Manage App, `Down` on the bottom row falls through to the
  next control to the right (e.g. `Restore Defaults` → `Close`) before
  wrapping to the active tab header, and `Up` from the active tab header wraps
  to the bottom control.
- **Tabbed dialogs:** `Left` / `Right` on the tab header switch tabs with
  wraparound. `Ctrl+Tab` / `Ctrl+Shift+Tab` and `Ctrl+PageDown` /
  `Ctrl+PageUp` switch tabs from anywhere in the dialog and move focus to the
  newly active tab header.
- **Vertical pane scrolling:** `Ctrl+Up` / `Ctrl+Down` scroll the active
  pane's `gtk::ScrolledWindow` vertically (`ScrollType::StepBackward` /
  `ScrollType::StepForward`), even when focus is on a header, footer, slider,
  or input widget.
- **Spin controls and sliders:** Disable scroll-wheel value changes on
  `gtk::SpinButton` and `gtk::Scale` with `crate::ui::disable_scroll_wheel` so
  wheel events scroll the enclosing `ScrolledWindow`. Restrict integer spin
  controls (`gtk::SpinButton` and `adw::SpinRow`) with
  `crate::ui::restrict_int_input`, and step non-negative integer spins by ±1
  on `+` / `-` (including numpad `+` / `-`). Sliders adjust with `Left` /
  `Right` and navigate focus with `Up` / `Down`.
- **Visible focus ring:** Whenever a dialog or action-menu popover opens
  (whether triggered by pointer or keyboard), or whenever keyboard navigation
  moves focus programmatically, call `window.set_focus_visible(true)` on the
  enclosing `gtk::Window` so GTK immediately renders the focus outline on the
  focused control. For dialogs, `AppWindow`'s `visible-dialog` watcher in
  `src/ui/window/focus.rs` enforces this centrally for every `adw::Dialog` and
  `adw::AlertDialog`.
- **Folder Sidebar row focus:** Keyboard focus is logically on one folder or
  file row; GTK may implement it through the tree list or row internals. A
  focused row is indicated only by selection shading, never by a blue focus
  outline; `assets/based.css` suppresses row focus outlines, with
  checkmark-mode selected outlines overriding it separately. Keep row shading
  visible only while the tree has `:focus-within`;
  Tab and Shift+Tab leave the tree, hide the shading without clearing the
  remembered row, and returning restores it. Hover shading and checkmark-mode
  accent outlines are separate indicators. Do not make row internals such as
  `GtkTreeExpander` or `GtkListItemWidget` user-reachable Tab stops.
- **Popovers:** Never intercept dialog or window navigation keys while focus is
  inside an open `gtk::Popover`. Install
  `crate::ui::install_popover_menu_key_dismiss` directly on every interactive
  `gtk::Popover` (done automatically by `AppWindow::connect_popover_focus`,
  `install_popover_menu_navigation`, and `popup_menu_popover`, and called
  explicitly on custom dialog popovers) so pressing `Menu`, `Alt+Menu`, or
  `Shift+F10` inside an open popover dismisses it instead of letting an
  embedded `gtk::Entry` open GTK's default text context menu on top of it
  (because `gtk::Popover` is a `gtk::Native`, key events do not propagate past
  it to an ancestor window or dialog). For every new main-window popover that
  should return focus on dismiss, register it with
  `AppWindow::connect_popover_focus` in `src/ui/window/focus.rs`, and add any
  stateless `win.*` action that does not open a dialog or claim focus elsewhere
  (especially actions that reuse or hide an open popover) to
  `FOCUS_NEUTRAL_ACTIONS` so `focus_action_chosen` does not suppress focus
  restoration when the popover closes. Every scrollable list popover wraps its
  list in a `gtk::ScrolledWindow` with `propagate_natural_height(true)` and
  caps `max_content_height` via `crate::ui::popover_max_list_height` so total
  popover height stays within two-thirds of the display height
  (`monitor_height * 2 / 3 - chrome`, falling back to window height and then a
  default) while always scrolling instead of overflowing the display. Use `crate::ui::ratchet_min_width` /
  `crate::ui::ratchet_min_height` for live-filtered popovers that should not
  shrink while open. The Folder Sidebar **Folder** popover is another exception:
  its recent-folder list is appended directly without a scroll cap, so the
  popover sizes to its contents. The status-bar Run Script popover is yet
  another exception: it
  shrinks vertically as its Filter hides rows, so it ratchets only width and
  syncs its scroller policy with `sync_pinned_list_scroller_policy` in
  `window.rs` (`Automatic` only when the list exceeds the cap, otherwise
  `Never` — `Automatic` imposes the scrollbar's minimum height as slack
  under short lists, while `Never` ignores `max_content_height` and
  allocates the full natural height). That sync runs after `set_child`
  attaches the content, because measuring the detached list at build time
  can understate its height and flip the policy on the first filter
  keystroke, shrinking the popover slightly and gaining a scrollbar.
  **Popover parenting:** menu popovers and any popover whose height comes
  from dynamically populated or multi-section content must be parented to a
  widget backed by a `GtkLayoutManager` (for example a `GtkBox`, `GtkOverlay`,
  `GtkButton`, `GtkToggleButton`, or `AdwActionRow`), with `set_pointing_to`
  translated into that parent's coordinate space when an ancestor is used. Do
  not parent them to `GtkLabel`, `GtkScrolledWindow`, `GtkPaned`,
  `AdwToolbarView`, or `AdwToastOverlay`: GTK 4.18 relies on the parent's
  layout-manager allocation pass to re-present a popover at full natural
  height after menu sections populate asynchronously or dynamic rows toggle
  visibility, and non-layout parents clip section separators or fail to resize
  open popovers. Use `crate::ui::popover_parent_and_point` or
  `crate::ui::popover_parent_and_rect` for coordinate-anchored popovers, and
  `crate::ui::parent_popover_to_anchor` (with
  `crate::ui::sync_popover_pointing_to_anchor` for open popovers whose anchor
  can shift) to anchor a popover to a widget while disabling `hexpand`/`vexpand`
  propagation into a `GtkBox` parent, keeping `pointing_to` synced on every
  show, and unparenting cleanly on destroy. Action-menu popovers (`gtk::Popover` and
  `gtk::PopoverMenu`, including `gtk::MenuButton` popovers) follow a standard
  convention backed by `crate::ui::install_popover_menu_navigation`,
  `crate::ui::install_menu_button_popover_navigation`, and
  `crate::ui::popup_menu_popover`:
  - **Tooltip suppression while open:** Any control that has a tooltip and opens
    a popover (status-bar fields, header/sidebar buttons, document tab headers,
    dialog dropdown-like buttons) must suppress its tooltip while its popover is
    visible so the tooltip never appears over or obscures the open popover, and
    restore it once the popover closes. Use
    `crate::ui::suppress_tooltip_while_popover_open` for widgets backed by
    `tooltip_text` (including dynamically updated tooltips).
  - **Opening & initial focus:** Whether opened via pointer (right-click or
    button click) or keyboard (`Menu`, `Shift+F10`, shortcut, or keyboard-armed
    action), focus moves immediately to the initial target item (or the first
    enabled item) with `window.set_focus_visible(true)` so the blue focus
    outline is visible right away. Every outlined control shares one
    faint, snappy focus outline in `based.css` (Adwaita's 50% accent
    colour, no transition; plain buttons keep Adwaita's per-variant
    outline offsets, while `GtkModelButton`s — which Adwaita leaves
    outline-less — get the full shorthand inside `based-menu-popover`
    popovers, the class `install_popover_menu_navigation` adds; custom
    toggle rows also match the native menu rows' 32px minimum height
    and horizontal padding, and the tab-overflow jump list's
    `button.tab-switcher-button` rows keep their document-accent colour
    while snapping like everything else; rows (entry rows included),
    entries, switches, check buttons, and scale sliders snap too,
    red error and green duplicate rings included, while popover
    open/close transitions are untouched for now), and
    `popup_menu_popover` strips
    GTK's built-in hover-grabs-focus motion controllers from `GtkModelButton`s
    so mouse hover and keyboard focus co-exist independently. Focusable items
    with context menus also open them on the keyboard context-menu key
    (`crate::ui::is_context_menu_key`: `Menu` or `Shift+F10`).
  - **In-popover navigation:** `Up` / `Down` and `Left` / `Right` cycle through
    enabled, visible, focusable items (`gtk::Button` and `GtkModelButton`) with
    wraparound, and `Home` / `End` jump to the first / last enabled item, each
    keeping the focus ring visible (`set_focus_visible(true)`). On a submenu
    trigger row, `Right` opens the submenu instead of stepping down; on a
    submenu's topmost "back" row, `Left` closes the submenu instead of wrapping
    up. `Enter` / `Space` activate the focused item, and `Esc` dismisses the
    popover and restores focus to the prior work-area widget. Input/search
    popovers (such as the Open menu's location entry, sidebar
    folder/search/trash popovers, and Run Script's presets/writable-folder
    popovers) start with focus in their text entry with
    `set_focus_visible(true)`.
  - **List headers:** A list popover shows a non-focusable all-caps caption
    header (`crate::ui::popover_header_label`) plus a separator when its
    anchor does not name the contents while it is open — standalone
    shortcut menus opened detached at the caret (Insert, Format, Trim
    Whitespace, Change Case, Wrap Lines), icon-only anchors whose
    tooltip is suppressed while open (Unsynced baselines, pinned Run
    Script presets, orphaned presets), and the status-bar line-ending
    field whose abbreviated label and suppressed tooltip do not name the
    contents (**EOL Conversion**). Popovers anchored to a visible text
    label that fully names its contents, and menus whose items self-describe
    (context/copy menus, tiny value menus), have no header. Headed
    `GtkPopoverMenu`s are built with `crate::ui::headed_popover_menu`
    (items wrapped below a custom header section by
    `crate::ui::wrap_menu_with_header`) so GTK renders the native separator.
    Headed custom popovers, custom action-list popovers (Run Script
    script actions, presets and install lists, writable-folder picker,
    status-bar whitespace finds, Folder Sidebar item menus), and Folder Sidebar
    table popovers (Folder, Unsynced baselines, Search, Trash) zero the
    generic popover contents padding (`based-trim-popover`) and keep
    their own content margins with 2px row spacing (the Unsynced
    baselines list is the exception: no inter-row spacing and native
    32px menu rows), matching
    standalone-menu padding instead of stacking generic-popover padding
    underneath. `GtkPopoverMenu`s already carry that padding (zero
    contents padding plus the menu box's 6px), so their custom rows
    (Open location and Scratchpads, the tab switcher) carry no extra
    edge margins on top of it. The tab switcher's internal separator
    likewise zeroes the menu separator margins
    (`based-tab-switcher-separator`), leaving only its section box's
    4px spacing around it. Every headed popover standardizes on 6px
    above and below its separator: standalone menus natively, the
    status-bar headed menus (EOL Conversion, MODE, built by
    `headed_popover_menu` with class
    `based-status-headed-popover`) via CSS pinning their separator
    margins at 6px — anchored inside `.status-bar` they would otherwise
    inherit that class's own 2px separator margins (application priority
    beats the theme's menu separator rule) — Unsynced baselines via its
    header's 4px bottom margin, zero box spacing, the status bar's 2px
    separator top margin, and a pinned 6px separator bottom margin
    (class `explorer-diffs-popover`), pinned Run Script via its
    header's 2px bottom margin, 2px box spacing, the status bar's 2px
    separator top margin, and a pinned 4px separator bottom margin
    (class `based-pinned-popover`), and Orphaned presets via its 4px box
    spacing plus the status bar's separator margins.
- **Function-key shortcuts with modifiers:** On GTK 4.18, `ShortcutController`
  (via `set_accels_for_action`) can match an unmodified `F<n>` trigger when
  `Ctrl+F<n>` is pressed (observed with `F12` / `Ctrl+F12` on an
  `Adw.ApplicationWindow` even though `EventControllerKey` receives
  `GDK_CONTROL_MASK`). Handle paired `F<n>` / `Ctrl+F<n>` shortcuts in a
  capture-phase `EventControllerKey` (like `based-spelling-keys` in
  `src/ui/window/editing.rs`) instead of `install_accels`.
- **Custom editor undo/redo actions:** On GTK 4.18, `GtkTextView` connects
  its `text.undo` / `text.redo` action-state updates to every buffer `notify`
  signal, not only `can-undo` / `can-redo`. With the native undo manager
  disabled, cursor and selection notifications can therefore disable the
  custom actions installed by `window/history.rs`. That integration re-syncs
  its history actions from a buffer `notify` handler connected after the
  view; keep that handler after `GtkTextView`'s connection if this code is
  reworked. The GTK smoke test covers F12 selection, popover dismissal,
  cursor collapse, and a first-attempt undo.

## Window Shell Conventions

- **Canonical path ownership:** Update `TabWorkspace` only through
  `AppWindow::sync_tab_path` (single tab) or `AppWindow::sync_tab_paths`
  (transactional batch for directory renames via `TabWorkspace::set_paths`).
  Both helpers panic if another tab already owns a target path, so new
  path-mutating flows must precheck ownership before mutating `Document`.
- **Action capabilities & chrome reconciliation:** Derive file, Markdown
  Preview, editing, and search action enablement from
  `core::workspace::TabCapabilities` (via `DocumentTab::capabilities()`).
  Reconcile chrome through `AppWindow::reconcile_tab_chrome(tab)` instead of
  invoking hand-picked subsets of `update_*` helpers. Keep
  `update_title_for`, `update_diff_button`, and `update_file_actions` free of
  cross-cutting side effects so refresh order stays explicit.
- **Save and close continuations:** In `file_actions.rs`, thread
  `PendingAction` through `PendingFlow` across save, Save As, overwrite
  confirmation, and baseline-copy callbacks. Dropping an unconsumed
  `PendingFlow` (cancellation or early return) automatically cancels any
  pending close transaction. Standalone close confirmation dialogs
  (`confirm_scratchpad_close_failure`, `require_saved_for`, and
  `diff_actions.rs`) still call `cancel_close_for` directly.
- **Tab history overlay layout:** `update_tab_history_overlay_visibility()`
  updates `tab_history_overlay.revealer`'s `margin-top` whenever visibility is
  refreshed so top-right alignment never depends on unrelated action updates.

## Tests

```sh
cargo test
```

One ignored UI smoke test runs feature groups on the same GTK thread with
a temporary baseline store. It covers
literal tab insertion, save/reload, Diff Mode and session restoration,
editing preferences (including **Spell Check Language** and its Off option),
read-only mode, Find/Replace, context-menu spelling suggestions (trimmed word
replacement, preserved whitespace, cursor placement, undo, no submenu for
correct or multi-word selections, read-only or Markdown Preview, final
section placement, language-picker filtering and popover sizing, and
ellipsized-value tooltip/suppression),
EOL conversion, all four indentation
operations, the whitespace indicator (including direct Alt switching,
popover opening and dismissal, and the find actions), settings defaults,
leading/trailing and blank-line
trim, Word Wrap,
the Insert Path submenu and Add Text from File insertion with selection,
baseline moves, links and copies, and the Diff
Mode accept, undo and confirm flow. It exercises inline inspection keys, selection
highlights, partial-line review, line endings, wrapped selection scrolling, pure
insertions and deletions, and long-document scroll placement after repeated
and rapid Accept/Undo operations. It compares incrementally updated panes
against a fresh render, including marker tags, mixed endings and copied text.
It also covers the external-change overwrite
prompt on save, Quit across dirty, accepted-review
and clean windows, Esc and window-close review-discard confirmations,
recent-menu ordering, lazy pruning, open-recent and per-entry removal, the
document title tooltip and tab context menu (including tooltip suppression while
the menu is open and focus restoration after dismissing it or choosing either
copy action), the Diff Mode path and timestamp headers,
New/Open availability and disabled Save As/Rename actions in Diff
Mode, duplicate-path redirection to the owning tab, active-tab reload
confirmation and identical-content detection, the Open menu's tooltip
suppression, CRLF
Enter handling, Add Text from File line-ending preservation, and that every editor and
diff buffer remains plain text. It checks that closing a window asks before
discarding unconfirmed hunks and releases its `AppWindow` state. Run it in a graphical session. Theme coverage
uses isolated directories and includes descriptor
errors, missing/invalid XML and parents, deterministic duplicates, inherited styles,
an example theme as a user bundle, saved-ID fallback without rewriting, and existing/future
editor plus all four diff buffers. Ordinary unit tests cover descriptor parsing,
discovery, colour fallback, contrast and stylesheet substitution, regular-file
read rejection, atomic-write fallback policy and permissions, save-size limits,
and the undo byte budget. The smoke test checks that closing Find in Files and
Run Script releases their state, and that stale search results don't change
the selection in an open or newly loaded editor. Core tests cover search
cancellation and bounded previews, private baselines, non-overwriting moves,
and cancelling and finishing scripts with inherited output pipes.

```sh
cargo test gtk_window_smoke -- --ignored
```

To rerun a single group, set `BASED_GTK_SMOKE_GROUP` to `editor`, `tabs`,
`files`, `sidebar`, `appearance`, `review`, or `dialogs`. Use `--nocapture`
to see which group is running. The default runs every group.

On a ChromeOS/Sommelier host whose Wayland bridge drops the display, force X11:
`GDK_BACKEND=x11 GTK_A11Y=none NO_AT_BRIDGE=1 dbus-run-session -- cargo test --locked gtk_window_smoke -- --ignored`.

Two pre-existing warnings are harmless during smoke runs: a `GtkLabel`
measurement notice (324 vs 339 px) and GtkSourceView's `No match style defined
nor 'search-match' style available` notice.

The GitHub Actions workflow runs formatting, clippy with `-D warnings`, the
unit tests, the ignored smoke test under Xvfb plus a DBus session with
`GTK_A11Y=none` and `NO_AT_BRIDGE=1`, and a separate `cargo check` on Rust 1.92.
The workflow installs `libspelling-1-dev` and the `hunspell-en-us` dictionary
for the spelling smoke scenario.

## Production builds

The committed release profile keeps `lto = "thin"` and leaves symbols in place,
which links quickly (about 20 s) and is the right default while developing. It
produces a binary of roughly 2.2 MB.

Builds for distribution should additionally strip the symbol table and let fat
LTO merge more code. Measured on Debian 13 on 2026-11-17:

| Profile | Binary | Build |
| --- | --- | --- |
| default release (`lto = "thin"`) | 2,218,216 B | ~20 s |
| `strip = true`, `lto = "fat"`, `codegen-units = 1` | 1,437,312 B (−35%) | ~2 min |
| the same plus `panic = "abort"` | 1,336,736 B (−40%) | ~2 min |

None of these settings change behaviour except `panic = "abort"`, which turns a
panic into an abort instead of unwinding through GTK callbacks; it also removes
the unwinding tables. Use it for distribution builds unless crash unwinding
matters to you.

Apply the profile overrides only when building for distribution, so normal
builds stay fast:

```sh
cargo build --release --config 'profile.release.lto="fat"' \
  --config 'profile.release.codegen-units=1' \
  --config 'profile.release.strip=true'

cargo install --locked --path . --config 'profile.release.lto="fat"' \
  --config 'profile.release.codegen-units=1' \
  --config 'profile.release.strip=true'
```

`cargo install` accepts the same overrides, so `install.sh` needs no change for
a smaller local install, and a tagged release may commit the settings to
`[profile.release]` instead.

For the full versioning, verification, tagging and GitHub publishing checklist,
see [Releasing](releasing.md).

Startup is dominated by GTK and the desktop's display bridge, not by the binary
size: a bare GTK window takes ~140 ms to appear on this ChromeOS/Sommelier
setup, and an empty Based window ~300 ms. The scheme files under
`$XDG_DATA_HOME/based/styles` are only rewritten when their content changes,
so a launch does not fsync them again.

## Notes and limitations

- One baseline per canonical path, no history. Renaming, moving or retargeting
  a symlink outside Based can change the path used for the association.
  Replacing a file at the same canonical path keeps its baseline. If the path
  changes, start a fresh baseline or re-link the old one in **Manage App… →
  Baselines**.
- Hunk rejection happens by leaving Diff Mode and editing the live text;
  rejection is not an in-Diff-Mode action.
- Files above 16 MiB are refused at open and reload, and a buffer that grows
  above that limit cannot be saved. The same limit applies to baselines, so the
  app cannot create a file it would refuse to reopen.
- Change notification relies on modification times, which is the portable
  approach for ChromeOS shared folders. A missing or inaccessible current path
  is treated separately, and in-place saves are refused while it is unavailable.
- Quit goes through the window's normal close flow: dirty tabs and tabs with
  accepted review changes each show their prompt; cancelling leaves the window open.
- Diff Mode disables Save As and Rename or Move on that tab. New File and Open
  File remain enabled because they open tabs.
- Sanitized copies of user theme XML are cached under
  `$XDG_DATA_HOME/based/styles` for the process lifetime and are not pruned
  when a bundle is removed.
- **ChromeOS/Baguette launch focus:** On ChromeOS builds using the Baguette
  (containerless) Linux environment, a Linux GUI app launched from the ChromeOS
  launcher can appear in the foreground without receiving keyboard focus. This
  affects Based and other Linux apps (confirmed with GNOME Text Editor), so
  it is a host window-manager limitation rather than an app bug. Native Wayland
  cannot request activation through Sommelier: it advertises `gtk_shell1`
  version 1 and `gtk_surface1` version 1, where `present` is a no-op, and it
  does not advertise `xdg_activation_v1` (GTK's `request_focus` needs
  `gtk_surface1` version 3). The X11 bridge does not override the host's
  decision for a new guest window either. Clicking the window focuses it
  normally, with no loss of data. Check for a ChromeOS update; the known
  workaround is to disable `chrome://flags/#crostini-containerless` (Baguette)
  and reinstall the Linux environment after backing up files.
