# based: Design Document

**Product:** `based`, a single-user desktop text editor for plaintext and Markdown with a baseline-comparison “Diff Mode”.

**Platform:** Linux with GTK 4.18, libadwaita 1.7, GtkSourceView 5.16 and libspelling 0.4 or newer. Developed and tested on Debian 13 (trixie), including the ChromeOS Linux environment. Ubuntu 24.04 is too old for the required GTK features.

**Audience:** users and contributors. This document describes the design and the decisions behind it.

**Core philosophy:** The live file is the source of truth. Each document has at most one baseline, kept in a central folder and advanced hunk by hunk. If the link between a file and its baseline breaks, the user loses only the comparison, never the document.

## 1. Overview

`based` is a single-window, tabbed desktop text editor with an optional,
collapsible folder-scoped Folder Sidebar. Each tab behaves as an
ordinary text editor until the user enters **Diff Mode** (`F5`), a per-tab
lazily instantiated split view comparing the live document against a single
saved baseline. The live document is on the left and read-only. The baseline is
on the right and “catches up” to the live document as the user accepts changes
one hunk at a time.

The baseline is a save point, not a history. There is at most one per canonical document path, and accepting a hunk moves it closer to the live text.

## 2. Scope and Constraints

- **Scope:** Localization and multi-user goals remain out of scope for 1.x.
- **Distribution:** source builds and the included `install.sh`/`uninstall.sh` for Linux desktops.
- **Content:** UTF-8 plaintext and Markdown (prose, notes, code). Files that are not valid UTF-8, contain a NUL byte, or exceed 16 MiB are refused at open and reload; a buffer above 16 MiB cannot be saved. Files above 1 MiB trigger a warning at open and reload because diffing runs in-process.
- **Line model:** line breaks follow GtkTextBuffer: `\n`, `\r\n`, a lone `\r`, and U+2029. The core uses the same definition so diff line numbers, indentation and status statistics agree with the editor.
- **Accepted risk:** renaming or moving a file outside the app can change its canonical path, leaving its old baseline behind. Replacing a file at the same canonical path keeps the existing baseline. **Manage App… → Baselines** can link an orphaned baseline by hand (section 5.6). **Rename or Move** carries the baseline along, and **Save As** offers to copy it to the new file.
- **Non-goals:** baseline history, automatic re-linking of baselines, hunk rejection from inside Diff Mode, collaboration, plugins, and Flatpak packaging.

## 3. Environment and Architecture

### 3.1 Development environment

- **OS:** Linux with GTK 4.18+, libadwaita 1.7+, GtkSourceView 5.16+ and libspelling 0.4+. Debian 13 (trixie) is the reference environment; GTK apps also display through the ChromeOS Linux Wayland bridge.
- **Toolchain:** Rust 1.92 or newer via rustup. Debian trixie’s `apt` Rust is 1.85; the GTK bindings and edition-2024 let-chains need a newer toolchain. VS Code with `rust-analyzer` is supported.
- **Libraries:** confirm with `pkg-config --modversion gtk4 libadwaita-1 gtksourceview-5`.
- **System packages needed:** `build-essential`, `pkg-config`, `libgtk-4-dev`, `libadwaita-1-dev`, `libgtksourceview-5-dev` and `libspelling-1-dev`. Install these before opening the project in VS Code, since the GTK crates’ build scripts need them and `rust-analyzer` will otherwise report build-script errors. Spell-check languages come from installed system dictionaries (`hunspell-<language>` or `aspell-<language>` packages).

### 3.2 Technology choices

| Concern | Choice | Notes |
| --- | --- | --- |
| Language | Rust (2024 edition) | Core invariants are well suited to Rust’s type system and test tooling. The `edition` in `Cargo.toml` is the Rust language edition, not a Based edition |
| UI toolkit | GTK4 + libadwaita | Via the `gtk4` and `libadwaita` crates |
| Text widget | GtkSourceView 5 | Via the `sourceview5` crate; plain-text editing with search, line numbers, current-line highlighting and bracket matching |
| Spelling suggestions | libspelling + Enchant-2 | Via the `libspelling` crate; on-demand context-menu suggestions only, with no text tags, underlines or background checking |
| Diff engine | `similar` crate | Line diffs plus inline (word-level) refinement |
| File I/O | `std::fs`, `libc` | Atomic temp-then-rename; baselines never use a direct-write fallback. Linux no-replace rename protects destinations for live-file moves and baseline links |
| Persistence | Plain files only | No database; under `$XDG_DATA_HOME/based/`: `appearance` (content font family and size), `theme` (chosen theme), `themes/` (user theme bundles), `styles/` (cached/sanitized GtkSourceView schemes), `behavior` (editing, spell-check language and session preferences), `file-chooser` (in-app file dialog preferences), `recent` and `recent-folders` (recent file and folder paths), `script-state` (Run Script selection, parameter drafts and presets), `session` (open tabs, active tab and Folder Sidebar state), `scratchpads/` (private checkpoints and bounded append-only journals), `baselines/` (private baseline store), and `docs/` (installed copy of `scripts.md`) |

### 3.3 Module layout

See [`development.md#architecture`](development.md#architecture) for the
authoritative module inventory.

The `core` modules have no GTK dependency, so hunk application, baseline
mapping, undo and the Diff Mode session logic (focus, inspection, accept,
accept all, undo) can be unit-tested headlessly with `cargo test`. This is
where the subtle bugs will be.

## 4. Storage

### 4.1 Baseline store location

All baselines live under:

```
$XDG_DATA_HOME/based/baselines/
```

which is normally `~/.local/share/based/baselines/`. No baseline or other persistent artifact is written next to the user’s documents, so project directories stay clean. Live-file saves briefly create a hidden temporary file in the document’s directory for atomic replacement; it is normally removed by the rename or by failure cleanup, though a crash can leave it behind.

### 4.2 Identity and layout

A document’s identity is its **canonical absolute path**, with symlinks resolved. The baseline mirrors that path under the store:

```
~/.local/share/based/baselines/
  home/you/notes/todo.md                 <- baseline of /home/you/notes/todo.md
  home/you/notes/projects/plan.md        <- baseline of /home/you/notes/projects/plan.md
```

- **Format:** an exact byte-for-byte copy of the baseline text. No metadata file, header or hash. Existence and modification time are sufficient.
- **Size:** baselines use the same 16 MiB cap as documents; the store refuses larger writes.
- **Symlinks:** resolved before mapping, so a symlink and its target share one baseline.
- **Inspectability:** because the layout mirrors the real filesystem, the store can be browsed, diffed with ordinary tools, backed up, or edited by hand.
- **Path conflicts:** if a path later changes from file to directory (or the reverse), a baseline write may fail. This is treated as a normal write failure (section 7).

### 4.3 Write discipline

- All baseline writes use a short-lived sibling temporary file and a rename. There is no direct-write fallback for baselines. Linking and copying use no-replace rename, including if the destination appears during the write.
- Baseline files are created with user-only permissions (at most `0600`) and new directories within the store use at most `0700`. The store root is made private before writing; a failure to secure it aborts the write. Users should also check their existing stores and backups, rather than relying on a future write to secure an old store.
- Ordinary replacement uses a short-named temporary file, preserving existing permission bits when supported. Ownership, ACLs, extended attributes, file capabilities and hard links are not preserved. A failed temporary write leaves the existing file untouched.
- Live-file saves verify the destination still matches the file version (`device`, `inode`, size, `mtime`, `ctime`) observed when opened, reloaded or confirmed for overwrite, and record the new timestamp and version directly from the written file handle. Only when the rename itself is rejected by a shared mount does the write fall back to a direct write.
- Baselines are never modified outside Diff Mode, except by **Create Baseline** (which writes the first baseline for a file), **Rename or Move** (which moves the baseline along with the file), **Save As** (which copies the baseline to the new file on request) and explicit actions in Manage App… → Baselines (delete, link, copy). Link and Copy act immediately; deletion requires confirmation. Moving a baseline always writes the destination first and removes the source afterwards, so a failure never loses it.

### 4.4 Chromebook storage notes

- **The baseline store always lives inside the Linux container**, even when the notes themselves are elsewhere. It is covered by the ChromeOS Linux backup and restore feature, and it is lost if the container is deleted without a backup. If the baselines matter, include the container in backups or periodically copy the baseline folder elsewhere.
- **Notes can live in either place.** Documents in the container’s home directory are the primary, best-tested case. Documents in ChromeOS folders shared with Linux (under `/mnt/chromeos/`, including Downloads or Drive if shared) also work, because identity is the canonical absolute path in both cases.
- **Caveats for shared ChromeOS folders:** change notification is unreliable (handled by the modification-time check in section 7), the path may be absent when the container starts (also section 7), and file operations may be slower.
- **Live-file saves on shared mounts:** temp-then-rename is attempted first. If the mount rejects the rename after the temporary file has been written, the save may fall back to a direct write. A failure while creating or writing the temporary file never touches the original.
- **One file, two paths:** if the same file is reachable under two different paths, each path gets its own baseline. This falls under the accepted breakage in section 2.

### 4.5 Recent documents

The header Open button shows a path field, **Browse…**, up to ten recent
files, and five scratchpads. The chooser, typed paths, and recent entries share
the same tab-opening rules: they focus an existing canonical path or open a
file without replacing another tab's draft. **Ctrl+O** opens the chooser directly.
See [Using Based](usage.md#using-the-editor) for path resolution, validation,
and menu behavior.

The list lives in `$XDG_DATA_HOME/based/recent` as one absolute path per
line, newest first, with no metadata. Canonical paths from successful opens,
Save As and Rename or Move are recorded. Paths that are not valid UTF-8 or
contain control characters are skipped. The list is capped at ten entries;
reopening a path moves it to the front and removes the duplicate.

Nothing is read or stat-ed at startup. The list is loaded when a path is
recorded and when the Open menu is about to be shown. At that point missing
files and duplicates are removed and the file is rewritten only if it changed;
if no entries remain, the state file is deleted. Paths under a shared-volume
mount that is currently unavailable are kept, because they can return when the
volume is reconnected. Removing the final entry deletes the state file. Write
failures are silent because the list is disposable, and deleting an entry never
touches the document itself.

### 4.6 Scratchpads

Five fixed color IDs identify independent plaintext documents under
`$XDG_DATA_HOME/based/scratchpads/`. Scratchpad tabs are opened on demand from
the Open File popover and have no live document path or baseline. Autosave
debounces edits per tab; closing a tab or the window flushes dirty pads and
requires an explicit decision if a write fails. With **Remember session state**
enabled, the session stores a scratchpad's color ID.

Each pad has a private UTF-8 checkpoint and optionally an append-only journal.
Small changes append a checksummed UTF-8 range replacement computed from the
common prefix and suffix. Large changes, or a journal that would exceed
256 KiB or 64 edits, write a fresh checkpoint by private atomic replacement.
A journal identifies its checkpoint by SHA-256. Compaction syncs a marker
with the new checkpoint hash before replacing the checkpoint, so recovery can
tell which version was installed. Replay drops an incomplete final record
and refuses a mismatched checkpoint. The checkpoint and journal together are
the source of truth.

### 4.7 Behavior and session layout

Behavior preferences are saved immediately to `$XDG_DATA_HOME/based/behavior`.
The optional spell-check language is stored in the same file as an Enchant
dictionary code; absent/empty is **Off**, the default. Auto Indentation, Tab
Width, Spaces per Indent, and Indentation Character
are global editing preferences; Sort tabs alphabetically is a tab-bar
ordering preference (off by default) that groups scratchpads at the start in
fixed color order, sorts named tabs case-insensitively by display name
(tie-breaking by path), keeps plain untitled tabs at the end, and disables
manual tab reordering while enabled. **Remember recent files and folders** is
on by default; turning it off deletes the recent-file and recent-folder state
files, hides their lists in menus and dialogs, and stops recording until
re-enabled, when history starts empty. Dialogs receive an explicit
recent-folders visibility flag instead of reading the state files themselves,
so stale state cannot leak through while the setting is off; deletion errors
are surfaced to the user.
The Behavior footer restores all Behavior defaults in one application and
save. Both Behavior and Appearance disable **Restore Defaults** at their
defaults; Appearance also accounts for the current dialog's font drafts.
**Remember session state** is on by default; its layout is stored privately
under `$XDG_DATA_HOME/based/session/` only while enabled. The layout contains
ordered file paths and scratchpad IDs (along with each tab's Read-Only, Word
Wrap, and Markdown Preview state), the active tab, and the sidebar folder,
visibility and width. It contains no document text. Quit captures the layout
before prompts
select or close tabs, updates identities for tabs saved during quit, and
commits only on completed quit.

## 5. Key Modules

### 5.1 Standard Editor Mode

- **Find and Replace:** `Ctrl+F` opens the Find bar; `Ctrl+H`, **Replace…** in the main menu, or the bar's expand toggle reveals a replacement field with **Replace** (`Enter`) and **Replace All** (`Ctrl+Enter`). Search is backed by GtkSourceView's `SearchContext` / `SearchSettings` (literal only, no regex) with live all-match highlighting (`search-match` style in the built-in schemes), a live match counter (`N of M` or `No matches` with an error ring on zero matches), compact **Aa** (Match Case) and **W** (Whole Word) toggles, and linked Previous/Next buttons. Invoking Find or Replace with a short single-line selection (at most 256 characters) pre-populates and selects the Find field without stealing X11 primary selection via incremental search; pressing `Ctrl+H` while Find is already open with a query focuses the Replace field directly. Incremental search anchors at the cursor/selection start instead of jumping to line 1. `Enter` / `Shift+Enter` in Find and `F3` / `Shift+F3` anywhere in the editor (even with the bar closed) navigate forward and backward with wraparound. Replace changes only a selection that exactly matches the current search options, then advances; otherwise it only selects the next match. Replace All collects non-overlapping matches in the whole buffer and edits them in reverse order, so replacement text is never searched again. Each operation is one undo step. An empty replacement deletes matches, zero matches or an empty query disables Replace and Replace All, and Replace All reports the match count. Tabs remain literal in queries and replacements. Replace actions are disabled for read-only documents and in Diff Mode; Find is available for read-only documents but disabled in Diff Mode. Closing the bar or entering Diff Mode clears match highlights. Escape closes the bar from any focus target in the window and returns focus to the editor; a visible dialog or an open popover keeps its own Escape handling. `window/search.rs` owns this behavior; the GTK smoke test covers pre-population, cursor-anchored search, Whole Word, bidirectional `F3`/`Shift+F3`, match count, replacement, undo and guards.
- **Blocked editor edits:** `window/editing.rs` observes edit action signals and captures editing keys that GTK does not process once the editor's input method is detached. The editor's status bar opens a dedicated non-modal `gtk::Popover` (`based-read-only-warning`, separate from the headed **MODE** `PopoverMenu`) showing only a yellow-outlined **Read Only** entry without grabbing focus; on locked tabs the entry is an inert label (sensitive so it is not dimmed, unfocusable, click-guarded, with hover highlight suppressed via `based-read-only-locked`, and without its checkmark or `Alt+R` hint). The warning popover is parented to a sensitive `gtk::Overlay` around the `RO` label so an insensitive (dimmed) `RO` field while a command runs never dims the notice (and showing the popover does not expand the status bar). It cancels and restarts its dismissal timer on each blocked edit. While the warning is visible, a transparent, non-focusable overlay shield covers the window content so pointer hover, cursors, tooltips, and clicks outside the warning popover are absorbed (dismissing the warning on press without reaching controls underneath), while keyboard events continue straight to the editor; losing window focus also dismisses the warning. Diff panes do not use this feedback.
- **Plain-text rendering:** every document is plain text. No language is ever attached to an editor or Diff Mode buffer, and syntax highlighting is disabled explicitly. Markdown headings, emphasis, code spans and list markers therefore appear literally, and `.rs`, `.md` and extensionless files are styled identically. GtkSourceView supplies line numbers, current-line highlighting and bracket matching. Find uses the buffer’s normal selection colours. Theme schemes supply the editor text, selection, cursor, current-line, gutter, bracket and review colours.
- **Editor history:** `core::edit_history` stores per-tab reversible splices, selection endpoints, and a position in each history. All tabs share one retained-memory budget. `window/history.rs` records GTK buffer edits after input normalization and overrides the editor view's native Undo and Redo actions. Because GtkTextView 4.18 refreshes its built-in `text.undo` and `text.redo` action enablement from every buffer property notification while the native undo manager is disabled, `window/history.rs` re-applies its own action sensitivity after every buffer notification so cursor and selection moves (including mouse clicks and **F12** spelling navigation) cannot leave the custom undo actions disabled. Replay bypasses the insert filter and keeps ordinary dirty-state tracking. Loading different text resets the tab's history; saving only ends a typing group. Diff Mode's baseline-accept history is independent.
- A clean text editor using GtkSourceView, with the usual open, save, search, and undo behavior. **Go to Line** (`Ctrl+G`, also in the menu) opens a small dialog for a line number; out-of-range numbers are clamped to the document. It is disabled while Diff Mode is showing. Clicking or dragging the left line-number gutter selects whole logical lines; the same gesture is installed on both full Diff Mode panes and is disabled in inspection.
- **Word Wrap** is a checked item in the main menu, backed by the boolean window action `win.word-wrap` and the **Alt+Z** accelerator. **Fullscreen** (`win.fullscreen`, **F11**) is a window-level toggle (not listed in the main menu) that calls `fullscreen()` / `unfullscreen()` on the window and stays synced with the window's `fullscreened` property in both editing mode and Diff Mode. **Ctrl+W** closes the active tab; **Ctrl+Q** quits through the window's normal close flow, prompting for each dirty tab or tab with accepted review changes. Each new tab starts with `WordChar` wrapping. Turning it off sets `None`, so long lines can be scrolled horizontally. This affects the editor display, including read-only files. The setting is per tab and the action is disabled in Diff Mode and Markdown Preview.
- **EOL Conversion** (status-bar **EOL Conversion** popover with **Windows (CRLF)** and **Unix (LF)**; not in the main menu) rewrites every GTK line break in the buffer to the chosen style: `\n`, `\r\n`, a lone `\r`, and U+2029. The trailing-newline state is preserved. The conversion is one undo step, keeps the cursor's line and column, and leaves the document dirty (the file on disk is untouched until saved, so Create Baseline and Confirm ask to save first). If the text already has that style (or has no line breaks) a toast says so and nothing changes. The action does nothing while Diff Mode is showing and is refused, with a toast, for read-only documents. The logic is `core::eol::convert_line_endings`; the window applies the result.
- **Open File:** `Ctrl+O` and **Open…** show the chooser. The header button shows
  a path entry, **Browse…**, recent files and scratchpads. A newly opened file
  reuses an untouched empty untitled tab or opens in a new tab, including
  while the active tab is in Diff Mode. Successful opens, Save As and Rename
  or Move record the canonical path. If that path is already open, Based
  focuses its existing tab; reopening it from the active editor tab — or
  choosing **Reload** (`win.reload`, `Ctrl+R`, main menu; enabled for
  non-scratchpad file-backed tabs outside Diff Mode) — requests
  a reload. With unsaved edits it asks **Reload from disk?** first; identical
  disk text for a clean document only updates the timestamp and keeps the
  cursor, scroll and undo history. Opening or reloading different text loads
  it verbatim and starts at the top of the document.
- **New File** (`Ctrl+N` and a header-bar icon beside Open) opens a new empty untitled tab and selects it (`new_tab_and_select`). It is not a File menu item and never prompts, since no document is replaced. It stays enabled in Diff Mode because it only opens a tab.
- **Copy Selected Text.** A flat `edit-copy-symbolic` button immediately right of Open File has tooltip `Copy Selected Text (Ctrl+C)`. Mouse clicks do not steal text focus. Weak focus-controller captures remember the last-focused editor/review view, including keyboard activation after tabbing to the button. In Diff Mode only the active full/inspection pair is eligible; stale hidden selections are ignored. The editor is used in editing mode. The button copies the selected text through the clipboard API, omitting display-only diff markers. Success says `Copied 3 characters to clipboard`, or `Copied 45 characters (6 lines) to clipboard` when more than one line is touched. Unicode scalar characters, including selected line terminators, are counted rather than bytes; trailing LF does not add another touched line. Counts use singular/plural and thousands separators (`core::textstats::copied_text_summary`). With no selection in the editor, or in a Diff Mode, Compare, or inspection pane, the whole active buffer/pane is selected and copied, which also makes the copied range visible; an empty buffer warns with `No selected text to copy!` and leaves the clipboard untouched. A successful copy briefly replaces the button icon with a checkmark for one second: `copy_flash` reuses the generation-guarded `FlashState`, so each copy restarts the timer and an older timer cannot restore the icon early. Native Ctrl+C and context-menu copies flash through `copy-clipboard` handlers on the editor and diff views; the diff handler, now in `window/clipboard.rs`, still omits display-only markers and stops the default signal. The tab context menu's file-name and full-path copies flash from their own actions. A warning copy leaves the icon unchanged, and the About dialog's version copy is not reflected because the header is hidden. Read-only views work normally. Inline review highlighting is not a text selection. Copying changes neither the document nor its dirty state or edit clock. In the editor native Ctrl+C is unchanged and shows no toast; Diff Mode panes intercept the copy signal only to omit display-only markers.
- **Save As** (`Ctrl+Shift+S`) saves the draft under a new path and leaves the original file and its baseline untouched. If the old path has a baseline and the new path has none, the user can choose **Copy Baseline** or **No Baseline**. A pending action runs after this prompt. A path already open in another tab is refused before writing. Choosing this tab's current path runs the normal Save flow, including the external-change guard. Save As is unavailable in Diff Mode.
- **Rename or Move** (`F2`) changes the canonical path without changing the draft, dirty state or undo history. The destination folder must already exist and existing live destinations are never replaced. A cross-filesystem move creates the destination exclusively with restrictive permissions, copies and syncs it, then removes the source. The destination timestamp is adopted only if the source still matched the version known to the editor; otherwise the external-change guard stays active. The baseline moves along and may replace an orphan at the destination. If that step fails after the live file moves, the old baseline remains available to re-link. The action is unavailable in Diff Mode; for an untitled document it opens Save As. See [usage](usage.md#using-the-editor) for path and dialog details.
- **Browse in Rename or Move.** The dialog's text is “Enter a new name and/or path.”, and the **...** browse button sits to the right of the input. Neither the button nor the input has a tooltip. The button opens a Save-style file chooser starting in the file's folder with its current name. The chosen absolute path is written into the input, and nothing is renamed until the user confirms the dialog, so all the rules above still apply. Choosing a name that is already used is refused at that point, as for typed input.
- **Insert** (right-click context menu via `win.insert-menu`, or standalone **Insert** menu via **Alt+I** / **Alt+Ins**) is a submenu grouping **Emoji** (`misc.insert-emoji`, `Ctrl+.`), **Symbol…** (`win.insert-symbol`, `Alt+.`), **File Path…** (`win.insert-path`), **Folder Path…** (`win.insert-folder-path`), and **Text from File…** (`win.insert-file`). Pressing **Alt+I** (or **Alt+Ins**) with focus in an editable editor opens a standalone popover at the caret containing those five items without the `< Insert` back row and clears Alt-held transient UI, while the regular context menu's `< Insert` back row shows a styled `Alt+I` hint pill beside `Insert`. The path items open Based's custom chooser starting in the document's folder (file mode for **File Path…**, folder mode for **Folder Path…**) and insert the chosen absolute path at the cursor like a paste: a selection is replaced, the inserted path stays selected, the edit is one undo step, and the document becomes dirty. Nothing is read, so there is no size, UTF-8, contents or folder-permission check and no large-file prompt. The **Insert** submenu heading and all Insert actions are disabled for read-only documents and unavailable in Diff Mode and Markdown Preview. The insert logic lives in `window/editing.rs`.
- **Text from File…** (**Insert** submenu, `win.insert-file`) lets the user choose a file and inserts its entire contents at the cursor, like a paste: a non-empty selection is replaced, the inserted text stays selected with the cursor at its end, and the edit is one undo step that leaves the document dirty. The chooser starts in the document's folder. Failure modes: the action does nothing in Diff Mode, is disabled for read-only documents (a toast explains if it is reached anyway), and refuses with an error dialog a path that is not a regular file, a file above 16 MiB, an unreadable file and a file that is not valid UTF-8; nothing is inserted in any of these cases. A file above the 1 MiB soft cap asks for confirmation first. An empty file inserts nothing and shows a toast. A leading UTF-8 byte-order mark is dropped. If the document has uniform LF or CRLF line endings, the inserted text is converted to that style so the insertion cannot make the document mixed; a document with no line breaks yet or with mixed endings keeps the file's endings as they are. Literal tabs are preserved. The logic is in `core::insert`; the window owns the chooser, the confirmation and the buffer edit.
- **Edit Indentation** targets the lines the selection touches, or all lines
  when there is no selection. `core::indent::plan` counts leading ASCII spaces
  or tabs; **Double** (`Ctrl+]`) and **Halve** (`Ctrl+[`) are always listed in
  the submenu, while **Add Space** (`Space`), **Remove Space** (`Shift+Space`),
  **Increase** (`Tab`), and **Decrease** (`Shift+Tab`) appear at the top of the
  submenu only when the current selection spans multiple lines (their shortcut
  hints are display-only `"accel"` attributes so they do not claim global
  accelerators). **Add Space** and **Remove Space** always use a one-space step
  regardless of **Indentation Character** and **Spaces per Indent**, and refuse
  tab-indented lines with a warning naming the first such line. **Increase**,
  **Decrease**, **Double** and **Halve** edit in the line's existing style; an
  increase or decrease step is **Spaces per Indent** spaces or one tab. Increase
  and Add Space also target empty lines. Decrease and Remove Space ignore the
  empty line after a final break; any participating target that cannot lose a
  full step causes a silent no-op. `Alt+Space` and `Alt+Shift+Space` run the
  same one-space add/remove operations while skipping truly empty lines
  (unindented non-empty lines still block `Alt+Shift+Space`).
  A mixed prefix or odd count for Halve reports the offending line and applies
  nothing. Doubling or halving zero indentation also reports a warning.
  `window/editing.rs` applies only the changed prefixes, as one undo step,
  without modifying line endings. The commands are unavailable in read-only
  documents and Diff Mode.

- **Format → Trim Whitespace** (right-click context menu, **Alt+F**, or standalone **Trim Whitespace** menu via **Alt+Del**, with an `Alt+Del` hint pill on the `< Trim Whitespace` back row; **Alt+Backspace** directly performs **Trailing** in an editable editor tab) is a submenu with **Leading** (`win.trim-leading-whitespace`), **Trailing** (`win.trim-trailing-whitespace`), **Blank Lines (strip)** (`win.trim-blank-lines-strip`) and **Blank Lines (remove)** (`win.trim-blank-lines-remove`). All four operate on the lines the selection touches, or every line when nothing is selected. Leading and Trailing remove leading or trailing ASCII spaces and tabs. Blank Lines (strip) keeps each blank line but removes all its ASCII spaces and tabs, leaving the line break. Blank Lines (remove) deletes every blank line, where blank means empty or containing only spaces and tabs. The synthetic empty line after a final newline is not treated as a blank line. Each operation is one undo step and shows a success toast with counts, using singular/plural and thousands separators (for example “5 leading whitespace characters were removed”, “3 blank lines were removed”, or “3 blank lines were stripped of 5 whitespace characters”). Each item is greyed out when it would do nothing; the submenu heading (`win.trim-whitespace-menu`, a no-op sensitivity action) is greyed out when all four are unavailable. Invoking an action directly when it has nothing to do reports the matching “No …” message. The actions are disabled for read-only documents and do nothing in Diff Mode. `core::whitespace` supplies `trim_leading_plan`, `trim_trailing_plan`, `blank_line_remove_plan` and `blank_line_strip_plan`, plus the corresponding `has_*` checks used when the context menu opens.
- **Spelling suggestions:** **Manage App… → Behavior → Spell Check Language**
  selects an installed Enchant dictionary from libspelling's provider; **Off**
  is the default. There are no underlines, text tags or background checks. In
  an editable editor tab, right-clicking a selection whose trimmed text is a
  single word with dictionary suggestions adds a final **Spelling** section
  with a submenu listing up to ten suggestions (its `< Spelling` back row
  carries an `F12` hint pill; clean words, multi-word
  selections, read-only tabs and Markdown Preview never get it; Diff Mode panes
  and process output use other menus). Leading/trailing whitespace is trimmed
  only for lookup: choosing a suggestion replaces just the trimmed word range,
  preserving that whitespace, leaves the document dirty with the cursor after
  the replacement, and is one undo step through the editor history. Pressing
  **F12** (`win.next-misspelled-word`) or **Shift+F12**
  (`win.previous-misspelled-word`) in an editable editor tab with a language
  selected scans on demand via `core::spelling::find_misspelled_word` and
  `Speller::check_word`, wrapping around silently while skipping URLs, paths,
  email addresses, tokens with digits or underscores, and mixed-case
  identifiers; a standalone top-right `editor_spelling_menu` popover opens
  (sharing the Alt-revealed Back/Forward overlay's top-right corner and
  search-bar top offset from `window/tab.rs` so both stay aligned, with the
  active tab's vertical scrollbar kept thin while either is visible)
  even when there are no suggestions (and updates its model in place while
  already visible to avoid flickering on repeated **F12** / **Shift+F12**
  presses, with a capture-phase key controller forwarding those keys; while the
  popover is open, navigation is anchored to the word target it shows so losing
  the editor selection to popover focus cannot re-find the same word, and
  choosing a suggestion validates and replaces that stored target range rather
  than requiring a matching live selection). It
  shows a dimmed non-focusable current-word row with an undimmed **+** button
  (`win.spelling-add`, calling `libspelling::Checker::add_word`, showing an
  `Added "<word>" to dictionary` success toast, and advancing in the last
  navigation direction) beside it, followed by up to ten suggestions. Below
  **Spell Check Language**, **Personal Dictionary** provides an **Edit** button
  (disabled when **Off**) that closes **Manage App…** and opens Enchant's
  `<lang>.dic` file (`core::spelling::personal_dictionary_path`) in a normal
  tab, creating an empty file if absent; saving that path calls
  `Speller::reload()` so removals take effect immediately. Navigation is a
  no-op when spelling is **Off**, read-only, Diff Mode,
  Markdown Preview or process output. The right-click **Spelling** submenu
  remains suggestions only (no underlines or background checks). `core::spelling` owns selection
  trimming, word scanning and suggestion normalization; `ui::spelling` owns the
  shared lazy `libspelling::Checker` and language list. If a saved language's dictionary
  is unavailable, it behaves as Off without substituting another language.
  The Behavior row uses an `adw::ActionRow` with a plain suffix box and
  `gtk::Popover` (mirroring the **Run Script** popover): it locks its width and
  allocated height while open (resetting the height lock on close so window
  resizes re-fit) so none of its corners move during filtering, shows long
  language names up to 48 characters in regular weight, and has a plain
  **Filter** entry (no icons; **Esc** clears non-empty text before closing,
  **Up**/**Down** traverses **Filter** and visible language rows with
  wraparound, **PgUp**/**PgDn** moves focus by a page of rows, **Home** steps
  to the first row and then **Filter**, and **End** at the end of **Filter**
  jumps to the last row) that filters installed languages by case-insensitive
  substring
  (showing a top-aligned **No matching languages** placeholder when nothing
  matches), while the inline selected descriptor is capped at 24 characters so
  it does not crowd the row's title and subtitle. If the selected descriptor is
  ellipsized in the row, the suffix container shows the full name as a tooltip,
  suppressed while the popover is open.
- **Format → Wrap Lines** (right-click context menu, **Alt+F**, or standalone **Wrap Lines** menu via **Alt+Enter**, with an `Alt+Enter` hint pill on `< Wrap Lines`; **Change Case** likewise opens standalone via **Alt+C** with an `Alt+C` hint pill on `< Change Case`) is a submenu (`win.wrap-lines-menu`, grouped with **Edit Indentation**, **Trim Whitespace**, and **Change Case** under **Format**, `win.format-menu`; pressing **Alt+F** with focus in an editable editor opens a standalone popover at the caret containing those four submenus without the `< Format` back row and clears Alt-held transient UI, while the regular context menu's `< Format` back row shows a styled `Alt+F` hint pill beside `Format`) with an inline **Max Width** row (a non-focusable label beside a focusable, non-selectable numeric button, default `80`, remembered for the session on `AppWindow`) and **Unwrap** (`win.unwrap-lines`). Both operate on the lines the selection touches, or every line when nothing is selected, as a single undo step, and are unavailable for empty or read-only documents, in Diff Mode, and in Markdown Preview. Clicking the width field focuses it without closing the menu; typing digits, **Backspace**, **+**, or **-** while it is focused updates the width without touching X11 PRIMARY selection or modifying the document until **Max Width** (outside the field) is clicked or **Enter** / **Space** is pressed. `core::wrap` handles plain-text paragraph splitting (by blank lines), indentation and literal-tab preservation (measuring tabs using `Behavior::tab_width`), overlong-word preservation, and line-ending preservation.
- **Status bar:** a bar under the editing area shows `bytes: <n>  chars: <n>  lines: <n> | Ln: <line>  Col: <col>  Pos: <pos>` on the left, and the line-ending style, `UTF-8` and the mode on the right. Every numeric field uses comma thousands separators (`bytes: 12,507`). `bytes` is the UTF-8 byte size of the current buffer text (unsaved edits included) and `chars` is its character count (Unicode scalar values). Both come from `core::textstats::text_stats`. The editor caches the string returned by GTK along with its whole-text measurement, so the status bar can refresh without making a second full-text copy into a Rust `String`. Cursor and selection moves reuse that measurement until the buffer changes. The bar also remembers the last measurement it displayed and ignores an identical one, so those refreshes do not re-format its labels or restyle the trailing-whitespace dot.

  `Ln`, `Col` and `Pos` are 1-based: `Col` counts characters and `Pos` is the byte offset plus one. While a selection exists, `Sel: <bytes> bytes, <lines> lines` replaces the `Pos` field; `Ln` and `Col` still describe the cursor, `<bytes>` is the UTF-8 size of the selected text, and `<lines>` counts the lines the selection touches (a selection ending exactly at the start of a line does not count that line). A selection covering the whole text shows `Sel: All` instead of the byte and line counts. The line-ending field reads `Unix (LF)`, `Windows (CRLF)` or `Mixed`; a text with no line breaks reads `Unix (LF)`. Lone CR and U+2029 breaks count as mixed, matching the line model. The mode field reads `INS`, `OVR` (overwrite mode, toggled by `Insert`), or `RO` (read-only). The numbers are computed in `core::textstats`.

  The whitespace indicator shows the highest-priority applicable action:
  mixed indentation (red `◪`), mixed whitespace (yellow `◪`), non-empty blank
  line (red `■`), or trailing whitespace (yellow `■`). The green `■` is inert.
  With at least two finds, holding Alt switches the indicator to the
  next-highest-priority find. Right-click opens a non-modal popover anchored to
  the indicator showing all applicable finds with their symbols; that mode
  stays open on Alt release and closes on an outside click or another
  right-click. Clicking a row runs the find without dismissing either mode.
  Escape, switching tabs, and window deactivation close the popover. The
  indicator tooltip is suppressed while the popover is visible. In the editor,
  **Ctrl+Space** and **Ctrl+Shift+Space** select the next or previous
  applicable range of the type currently advertised by the indicator, wrapping
  in either direction; holding Alt while pressing them targets the Alt-revealed
  secondary type. With no issue the keys are consumed without changing the
  buffer. All four actions are available in read-only editors and select the
  requested applicable range, focus the editor, and wrap. The cached
  `core::textstats` measurement determines which conditions are present;
  `core::whitespace` supplies the next and previous ranges. Diff Mode has no
  indicator.

  **Last edit:** after the cursor field the editor bar shows the time since the most recent in-memory edit (any change to the buffer made by the user, including paste, Replace, EOL Conversion, indentation editing, Insert and undo), for example `31 seconds ago` or `5 minutes ago`, without a label prefix. The elapsed time shows a single unit, floored: seconds below a minute, minutes below an hour, hours beyond (`core::elapsed`). The field is hidden until the first edit and clears after opening, reloading, or saving the document. A one-shot timer keeps the text current and is rescheduled each time for the moment the text can next change (`core::elapsed::next_refresh_secs`): every second during the first minute, then at each minute boundary, then at each hour boundary. After the first minute, an idle window wakes up at most once a minute. A new edit restarts the timer, and clearing the edit cancels it. The timer holds the window weakly and does nothing once the window is freed. Diff Mode pane bars do not have this field; their headers show an absolute last-edit or last-save timestamp instead. The status bar's non-widget state (cached buffer measurement, idle-refresh flag, last-edit instant, wall-clock edit time and timer) lives in `StatusState` in `window/status.rs`.
  During the first second after an edit the field reads `just now`; at one second it becomes `1 second ago`. Refresh timing and the later minute/hour boundaries are unchanged.
  The timer also pauses while the window is inactive: losing focus cancels it, and regaining focus refreshes the text once and reschedules it (`connect_status_activity`), so idle background windows cause no periodic wakeups.

  Text, cursor, selection and mode signals are coalesced into one idle refresh.
  Cursor and selection changes reuse cached text measurements. Clicking the
  line-ending field opens **Windows (CRLF)** and **Unix (LF)**. The mode field
  opens the headed **MODE** popover: **Read Only** (`win.read-only`, toggled
  with **Alt+R**) above **Markdown Preview** (`win.markdown-preview`,
  toggled with **Alt+P**) on any tab outside Diff Mode and not currently
  running a command (`DocumentTab::markdown_eligible`; a running process
  tab's preview would snapshot a live stream and hide its Stop/Rerun
  controls, while finished command output previews like any document,
  with relative links resolving against the command's working directory,
  and (re)starting a command leaves preview). Both items
  are custom toggle rows with a checkmark after the label and an
  accelerator hint, like **Word Wrap** in the main menu; row visibility
  follows the tab's preview state, and the read-only warning form drops
  the header and hides the **Markdown Preview** row. Read Only is a
  per-document setting that
  leaves the text unchanged.
- **Literal tabs:** tabs are preserved in opened, reloaded, pasted and dropped
  text. They have no effect on dirty or read-only state. The insert handler
  normalizes only line endings. The editor and all Diff Mode views display
  tabs at the configured **Tab Width** (two columns by default); diff tab
  marks do not enter buffer text.
  - With no selection, **Tab** inserts **Spaces per Indent** spaces or one
    literal tab according to **Indentation Character**. In overwrite mode it replaces the next character
    on the line. When **Auto Indentation** is enabled (the default), **Enter**
    uses GtkSourceView's auto-indent to copy the previous line's indentation
    verbatim; pressing **BackSpace** immediately afterward (with no intervening
    input, selection, or cursor move) deletes that exact auto-inserted range as
    one undo step, and pressing **Enter** again immediately strips that blank
    line's auto-inserted whitespace while moving the indent to the new line.
  - **Tab** indents every touched line of a selection, including truly empty
    lines. **Shift+Tab** removes a full indentation step from every touched
    line of a selection, or from the cursor's line with no selection, silently
    aborting if any participating line lacks a full step. When a selection
    spans multiple lines, **Space** and **Shift+Space** run **Add Space** and
    **Remove Space** on the touched lines instead of replacing the selection;
    **Alt+Space** and **Alt+Shift+Space** do the same while skipping truly empty
    lines.
    All use the same prefix rules as the menu commands, and each is one
    undo step.
- **User Guide** (`win.user-guide`, **F1**, and a main-menu item above **About Based**) opens the compile-time-embedded `docs/guide.md` in a clean, strictly read-only `User Guide.md` tab via `open_reference_tab` (`locked_read_only`, like process-output tabs, so `Alt+R` is disabled and the headed MODE popover omits the inert, hint-less **Read Only** row whenever **Markdown Preview** is shown instead — the blocked-edit warning still shows it; the MODE field itself stays sensitive so the popover subtree is not dimmed), reusing and focusing the existing tab if it is already open. The script authoring guide opened from the Run dialog's document icon uses the same path for `docs/scripts.md`; a file-backed `scripts.md` opened from disk is ordinary. **Save As** from a reference tab binds it to the chosen file and clears the lock.
- **About Based** (menu) opens a dialog that shows everything at once, with no tabs or extra pages: the app name, the version (a blue button that copies it to the clipboard when clicked), a short description, the release date, a copyright line (`© 2026 Robert Hewitt (avernite)`), and the no-warranty notice linking to the MIT License. Name, version, author and description are read from `Cargo.toml` at compile time. The release date is the compiled-in `RELEASE_DATE` constant in `ui::about_dialog`, rendered as `Released {RELEASE_DATE}.`
- Per open file, two in-memory buffers matter: the **Live Draft (`D`)**, and the **Baseline (`S`)**, loaded from the baseline store when Diff Mode is entered.
- Normal saves write `D` to the live file only.
- **Unsaved-changes tint:** besides the slightly raised `●` at 80% size and two spaces before the file name in the title, a dirty document gives the window the `based-dirty` CSS class, which gently tints only the main window's header bar with the scheme's `based:accent` colour (a 35% blend with the normal header-bar background, resolved by `ui::theme_palette`; the dark default is `#e0b36b`, the light default `#b36605`, and an explicit style overrides either). A dedicated class on the main header bar keeps dialogs such as Manage App untinted. Status bars keep their normal appearance. `update_title` toggles the class, so it follows every change of the dirty flag. A read-only document shows the `system-lock-screen-symbolic` padlock instead of a textual suffix: `DocumentTab::tab_icon_name()` is the single precedence source for both the tab page icon and the leading header-bar image (process tabs take precedence — play while running, then the log-view icon, then the idle gear — and scratchpads keep their swatch on the tab but show the padlock in the header when read-only), and `update_title` is refreshed whenever read-only or process state changes. The plain-text OS window title keeps the ` (Read-Only)` suffix, since a window title cannot carry an icon. The header title is a custom ellipsized label; `update_title` sets its full-path tooltip, or clears it for an untitled document. The tooltip is suppressed while the tab context menu is visible and restored when it closes. Right-clicking the title opens the same tab header context menu (`tab_popover`) for the active tab (`win.copy-tab-file-name`, `win.copy-tab-full-path`, `win.close-other-saved-tabs`, `win.open-tab-folder-in-sidebar`, and the overflow tab switcher when applicable), flashing the header copy button's checkmark with no toast on copy and restoring focus on close. Right-clicking anywhere in a tab header (except its close button) opens that same popover for the clicked tab without switching tabs, suppressing that tab's tooltip while visible. **Alt+right-click** and **Alt+Menu** open the active tab's header menu from any tab content surface — editor, Markdown Preview, process log, Diff Mode / Compare review panes (including `"No file"` absent panes), Folder Compare overview list/empty state, and Folder Compare summary panes — while excluding surrounding chrome (search bars, status bars, scrollbars, diff/summary toolbars, pane headers, path/filter bars, column headers, sidebar, and popovers). Non-text surfaces anchor **Alt+Menu** at the focused row when visible or near the top-left of the content area below the toolbar.
- The app has switchable themes (section 5.7). The default is the dark, low-glare `Based Dark` theme with soft, low-contrast colours. Editor and diff content use a larger monospace size than the rest of the UI; the line-number gutters scale with it.
- A folder is optional. The Folder Sidebar loads subdirectories lazily; its recursive baseline indicator captures open-tab texts on the GTK thread and compares them against the store on a worker. Refresh requests coalesce, and results for a superseded request or hidden sidebar are discarded.
- **Find in Files** captures dirty buffers at search start and searches files on a worker thread. The matcher checks cancellation within lines, stops collecting after the result limit, and stores a bounded preview for each hit. Previews draw tabs as arrows; results retain the original query, match options and coordinates. The jump checks the target editor's current line before selecting anything. A stale result leaves the search dialog open with a refresh message. The dialog does not navigate a target while it is in Diff Mode.
- **Run Script** and pinned presets share a launch and completion path that collects bounded output from nonblocking pipes on a worker thread. A process group is terminated on cancellation or output overflow; inherited pipes cannot block completion. Unsandboxed runs require explicit confirmation. Bubblewrap modes restrict direct filesystem writes, not reads or access to host networking and session services.
- **Run Script forms** use a GTK-free evaluator shared by the dialog and pinned presets. Based evaluates typed header rules against form values without executing the script. Hidden and disabled fields keep their drafts but are absent from validation and launch inputs.

### 5.2 Diff Mode (Review Changes)

Entered from the **Review Changes (F5)** header button or `F5`. There is no main-menu entry. The header button reads **Review Changes (F5)** only once the open file has a baseline; before that it is **Create Baseline**, or **Save As** while the document is untitled (section 5.5), and `F5` only shows a short notice.

- **Left pane:** the live document `D`, **read-only**, with changed regions highlighted. Its header shows the canonical live path, shortening the home directory to `~` and middle-ellipsizing as needed, with the full path as a tooltip.
- **Right pane:** the baseline `S`, read-only to the user, mutated in memory only by the accept and undo commands. Its header reads `Baseline`. Both headers show a right-aligned local timestamp in `YYYY-MM-DD HH:MM` form. The live time is the last in-memory edit, or the file mtime before the first edit; the baseline time is the baseline file's mtime, so in-memory accepts do not change it. The live tooltip reads **Last edit** after an edit or **Last saved** before one; the baseline tooltip reads **Last saved**. The Confirm button shows the uncommitted accepted count, for example `Confirm (1 change)` or `Confirm (3 changes)`. Whole-hunk and individual inline accepts each add one; Accept All adds the number of whole hunks accepted and is one undo step. Undo restores the previous count. The count is independent of remaining hunk regrouping.
- **Pane status bars:** each pane has a status bar below it showing `bytes`, `chars`, `lines` (with thousands separators), the line-ending style and `UTF-8` for that pane's text. The panes are read-only with hidden cursors, so the cursor and insert-mode fields are omitted. The bars are refreshed on every render (entering Diff Mode, accept, accept all, undo), so the baseline bar reflects the in-memory `S`.
- **Highlighting:** line-level hunks as background tags, plus word-level highlights within changed lines (from `similar`'s inline diff) so single-word edits inside long paragraphs are visible. Adjacent changed words separated only by whitespace share one continuous highlight; unchanged words and punctuation separate highlights, matching the inline review units. Normal hunks and words use two fixed amber shades; focused regions use two fixed red shades. Dark themes use white foregrounds; light themes use black foregrounds and lighter backgrounds. Dedicated XML styles can override each exact opaque pair; no editor-background blending is used. Blank lines inside a hunk show a display-only pilcrow (`¶`) with the word-level background (strong amber, or strong red when the hunk is focused) and a faded foreground, so an empty change stays visible without looking like real text. The marker is stripped from copied and accepted text. When the last hunk changes content on a side that ends with a newline while the other side does not, the display-only line after that newline belongs to that hunk and is marked the same way; a pure insertion or deletion at the end of the file does not mark the unchanged side's final newline. A focused pure insertion or deletion shows a 3px strong-red boundary bar on the pane whose side is empty, at the exact insertion/deletion point, so that pane still shows where the change belongs. The bar scrolls with its text on both axes. In the full diff, line numbers on the focused hunk's rows use the theme's stronger `current-line-number` style (bold unless the theme explicitly sets `bold="false"`, matching the editor's cursor-line number; derived translucent gutter colours are not applied again to the custom renderer), including the single boundary row when that side is empty; all other rows use the normal `line-numbers` style. Inspection panes continue to hide line numbers.
- **Re-diff:** entering Diff Mode and inline inspection accepts compute the line diff with `similar`'s Patience algorithm (keeping alignments stable across moved blocks) and a one-second deadline (a timed-out diff is still valid and the UI remains usable). Whole-hunk Accept updates the existing diff incrementally — removing the accepted hunk and its inline spans, shifting later baseline line numbers, keeping unrelated hunks stable, and applying blank-line coalescing locally on newly adjacent neighbors — falling back to a full re-diff only when a line boundary merges or splits across the edit. Undo restores the previous diff from its bounded undo copy without re-diffing, and Accept All clears the diff in one pass.
- **Initial state:** every time Diff Mode is entered, vertical and horizontal scrolling in both panes is reset to zero and no hunk is focused, so the user starts at the top of the file. The first `Up`, `Down`, Previous or Next input focuses the first hunk (in either direction), scrolls both panes to their own anchors and resets horizontal scrolling. Until a hunk is focused, **Inspect** and **Accept** are disabled and `Right` does nothing. **Accept All** works from the full diff.
- **No word wrap in the full diff:** both panes use `WrapMode::None`, so a line is one display row and the panes stay aligned vertically; long lines scroll horizontally.
- **Equal widths:** the panes sit in a homogeneous `GtkBox`, so they are the same width (within one pixel) at any window size. The divider is a CSS border on the right pane, which takes no part in the allocation. Pane titles ellipsize (the full path is in a tooltip) so a long path cannot widen one pane.
- **Scrolling:** each pane scrolls independently in both axes. Mouse wheel, scrollbar, touchpad and Page Up/Page Down affect only the pane being scrolled. Moving focus to a hunk with Up/Down or the toolbar buttons scrolls each pane to its own anchor, resets both horizontal positions to zero, and clears any existing text selection in both panes; focus changes from Accept/Undo do the same for scroll position. The full diff leaves lines unwrapped. Page Up and Page Down work normally (on the Chromebook keyboard these are Alt+Up and Alt+Down at the system level).
  Accept and Undo reuse indexes of GTK line boundaries. The session describes the baseline splice in line coordinates, including surrounding rows when necessary for line-ending context. GTK only reads back that window for a small edit and preserves layout and marks outside it. The panes update changed highlight ranges and blank-line markers; large marker batches can update a pane in one operation. During buffer updates and hunk placement, each pane validates its anchor and settles its layout independently across frames. A generation counter makes the latest scroll request win (including rapid Accept → Undo); unmapping cancels pending placement. This prevents deferred long-document layout from pulling a pane away from the restored hunk.
- **Scroll alignment:** the panes have different line counts around changed hunks. Each pane scrolls to the focused hunk’s own line anchor; the two panes are not linked and may use different adjustment values. Horizontal scrolling is reset to zero on hunk navigation.
- **Entering does not save `D`.** Diff Mode compares the baseline with the current editor text, so unsaved edits can be reviewed and navigated immediately. Accepting and undoing stay in memory and need no save. **Confirm** and **Create Baseline** need a saved document: a dirty document gets a **Cancel / Save** prompt, and choosing Save saves first and then commits the baseline. Cancelling or dismissing the prompt changes nothing and keeps the current Diff Mode view open. Closing the window confirms before discarding accepted in-memory hunks and never writes the baseline; a dirty live document still gets its save prompt first.
- **Untitled documents:** until the document has a path, the header button reads **Save As** on a blue (suggested-action) background and opens the Save As dialog. `F5` does nothing, because a baseline must be keyed by path. Once saved, the button becomes **Create Baseline**.
- **No changes:** if `S` already equals the current `D` when the user opens Review Changes, the header button briefly reads **No Changes** and Diff Mode is not entered.
- **In sync:** when the diff is empty, both panes stay visible with identical content. Previous, Next, Inspect, Accept and Accept All are disabled; Undo is enabled whenever the undo stack has an entry. Green Confirm indicates completion. There is no information row or separate “No differences” status page.
- **Close/Back/Confirm button:** the right-aligned toolbar button reads **Close** in the full diff or **Back** in inspection while no uncommitted changes have been accepted. With uncommitted accepts it reads **Confirm** in either view; **Confirm** turns green when no differences remain. Confirm writes the accepted baseline to disk. A partial Confirm stays in the current view, resets the accepted count and clears accept-Undo history, preserving focus and scroll position; in inspection it becomes Back. Green Confirm writes and returns to Standard Editor Mode. Back returns to the full diff without writing and becomes Close; Close returns to the editor without writing. Closing the window asks before discarding only uncommitted accepts, and still offers to save a dirty live document first.
- **Dialogs own the keyboard:** while a save prompt, error dialog or Manage App… is open, Diff Mode ignores its navigation and accept keys, so dialog keyboard input cannot also trigger a hunk action.
- **File actions while reviewing:** Save As and Rename or Move are disabled on a tab while Diff Mode is showing. New File and Open File stay enabled because they open other tabs. Finishing or closing the review restores the other file actions.

#### Hunk inspection

Inspection uses `based:focused-hunk` (white on dark red in dark themes;
black on pale red in light themes) for
unselected inline differences, with no added bold or underline. The selected
change retains `based:focused-word` (the stronger red pair); zero-width
boundaries use a strong-red overlay caret at the exact insertion/deletion point.
These tags cover only difference spans, not
whole hunks. Full Diff Mode retains amber inline backgrounds. Theme switches
update both inspection foreground/background pairs.

- **Entry and exit.** With a focused hunk, **Inspect** (left of **Accept**) or `Enter` switches to inspection within the current Diff Mode session. With no uncommitted accepts the right-aligned Close/Confirm control becomes **Back**, with tooltip `Return to full view (Enter)`; there is no separate Back button beside Accept. Back returns to the full diff without changing the selection or writing to disk. Pending accepts take priority: the control is Confirm until committed or undone. `Esc` and `Enter` always return to the full diff from inspection, preserving pending accepts. The Accept label is unchanged between views, while its tooltip distinguishes a selected hunk from a selected change. There is no hunk-position counter, keyboard-help row or change-description row. Panes sit immediately below the toolbar. Other tooltips remain short. Close has no tooltip; Confirm says `Update baseline` or, when green, `Sync baseline`. A new session always starts in the full diff.
- **Presentation.** A separate persistent pair of read-only inspection panes shows the selected change's containing hunk. Exact LF, CRLF and final-line boundaries are retained. Inspection uses `WrapMode::WordChar`, hides excerpt-relative line numbers and scrolls independently. No whole-hunk background is applied: unchanged context uses the normal editor background, other differences use the focused-hunk review palette, and the selected change uses the stronger focused-word palette. Text selections intersect the review range with those word-level spans so adjacent whitespace is not selected; block selections cover their full range. Both are rebased to excerpt character offsets and highlighted with the focused palette without an underline. Blank-line pilcrows use the focused-hunk layer when unselected, and the selected change's focused-word layer covers any marker inside its range. Empty ranges use a 3px strong-red overlay caret at the exact boundary; no adjacent character is tagged or styled as part of the edit. The caret scrolls with the text and is repositioned after wrapping or resizing. Its overlay stays mapped and paints only while active, so a caret repaint never depends on widget map or allocation timing. Full Diff Mode retains its existing whole-hunk highlighting, and marks the empty side of a focused pure insertion or deletion with the same 3px strong-red boundary bar; unfocused hunks get no full-pane boundary marker. Pane headers keep the live path or `Baseline` label and their timestamps, with no empty-side annotations. Status bars describe the excerpts. There is no change-description label. Each pane scrolls to the selected character offset, not simply to the top. Focus restoration targets the active pane pair.
- **Review actions.** In inspection, Previous/Next and Up/Down traverse a globally ordered list of pending individual changes, including changes within the same hunk, without wrapping. Accept/Right applies only the selected unit. Live-text byte offsets anchor advancement after re-diffing, and the pre-accept hunk's live byte span defines the inspected region, so a re-diff split or shrink still counts as one region and keeps the pinned lines visible as unhighlighted context until the region is drained or navigation moves outside it. A successor inside that span is followed; otherwise, while pending changes remain in the span, the nearest remaining change above the accepted one is selected. Inspection advances to the next pending hunk only when the region is drained; with no next hunk it falls back to the last remaining change. Accepting the final change returns to the full, in-sync view. Undo restores both hunk and inline selection while inspection is active; after automatic exit, Undo restores a full-diff selection. Toggling an unchanged inspection remembers the selected unit. Full Diff Mode retains whole-hunk accepts and **Accept All**.
- **Commit and return.** Confirm retains its save behavior. A successful partial Confirm retains inspection, selection and scroll positions, clears accept history and changes the right-aligned button to Back. Back returns to the full diff; Close is available there. Cancelling the save prompt or a write failure leaves inspection and pending accepts intact.
- **Inline change model.** `core::inline` represents paired baseline/live byte ranges, not GTK line or visual-row coordinates. Equally sized line blocks are paired positionally using the existing diff policy. Consecutive word-token Delete/Insert runs form one atomic replacement; equal non-whitespace tokens separate review units, while equal whitespace — including matching line breaks and indentation between consecutive lines of the same hunk — bridges adjacent changes into one phrase-level unit. Bridged whitespace extends both ranges when a change continues, and identical leading/trailing whitespace is trimmed from review units, so applying one never duplicates whitespace. Line terminators are separate units and never normalized. A wholly inserted/deleted hunk is one atomic block: the complete non-empty excerpt uses the stronger focused-red background, Right accepts it in one undoable step, and Up/Down moves to another change rather than another line. Unequal non-empty multiline replacements — and equal-length multiline replacements whose paired lines share no meaningful unchanged content (such as unrelated blocks matching only stray punctuation) — use an atomic block fallback and whole-line highlights rather than guessing a pairing. Applying a change validates UTF-8 range boundaries and replaces only its baseline range. The session regenerates changes after every accept/undo, retaining exact undo selection and advancing by immutable live coordinates. Deterministic randomized tests cover arbitrary acceptance order, regrouping, Unicode, whitespace, mixed endings and convergence to byte-identical live text.
- **Persistent full diff.** Each pane has a transition-free GTK stack holding full-document and inspection views with distinct buffers and adjustments. Inspection never replaces or rewraps the full-document buffers. A session content revision changes only on Accept/Undo; the full diff updates its baseline incrementally and caches whole-document statistics at that revision. A plain toggle does not fetch or edit full buffer text, recompute whole-document statistics, retag the full diff, or queue scroll placement. Full-diff viewport positions are retained naturally, without opacity masking or viewport snapshots. Inspection navigation and text changes position the retained full views at the recomputed hunk, synchronously validating their anchors before they are shown; generation-guarded placement also handles deferred GTK layout. Full and inspection placement have independent generations. Unmapping cancels both. The long-document smoke scenario checks retained buffer identities, zero buffer edits and zero scroll requests for plain toggles, exact vertical/horizontal position retention, return latency, and hunk visibility on presented frames through navigation, Accept/Undo and rapid transitions.

#### Compare Files and Folder Compare

Compare tabs reuse the same `DiffSession` (left → right) and `DiffPage` as
Diff Mode via `core::review_target::ReviewTarget::{Baseline, FilePair}` and
parameterized toolbar wording. **Swap Sides** exchanges left and right at the
tab level (prompting before discarding uncommitted accepts). Opening two
identical files opens the comparison tab in Diff Mode and shows a neutral
**Files are identical** toast. Closing a standalone Compare Files review
closes the tab directly (prompting first when uncommitted accepts exist);
confirming all changes writes the right-hand file, shows **Files are
identical**, and stays in Diff Mode (or returns to the Folder Compare overview and
refreshes the row).

- **Pair identity:** `TabWorkspace` tracks each compare tab by its unordered
  canonical pair `{min(A, B), max(A, B)}`. Opening `(B, A)` focuses the
  existing tab instead of opening a duplicate.
- **Write rules:** `ReviewTarget::FilePair` commits use the same atomic
  temp-then-rename live-file write rules as ordinary saves (never baseline
  private-store rules). **Confirm** refuses to write while either side is open
  in a dirty editor tab, checks `FileVersion` and bytes against the snapshot
  taken at open/refresh (prompting **Cancel / Overwrite** on real external
  changes), and silently reloads a clean open tab of the right-hand file.
- **Folder Compare and staleness:** `core::folder_compare` scans both trees on
  a background thread with symlink/cycle protection, nested-root exclusion,
  status roll-ups, and a truncation cap. Non-text openable rows (**Type
  mismatch**, **Too large**, and empty one-sided folders) open in a lightweight
  read-only two-pane summary view (`ui::folder_compare_summary`) with no
  `DiffSession`, no text editor, no external-change prompts, and no **Swap
  Sides** button. Both summary views and one-sided file views expose explicit
  left/right side actions derived from `core::folder_compare::row_side_actions`.
  Destructive overwrites (including file ↔ folder replacements) go through
  `replace_side_entry`, which stages the incoming entry in a unique hidden
  sibling before moving the destination to a unique hidden backup via
  no-replace rename, rolling back if installing the staged entry fails and
  reporting any post-install backup cleanup failure without rolling back. While
  a Folder Compare tab is active and idle, a background metadata-only watcher
  calls `folder_snapshot_matches` to highlight the **Refresh** button when
  either tree changes on disk. It polls every 1 s when checks complete in
  `<= 200 ms`, backs off to `10 × elapsed` (capped at 30 s) when slower, and
  resets to 1 s on **Refresh** / `F5` or a new scan.
- **Multi-selection and batch copy:** `core::folder_compare::selection` owns
  the GTK-free selection state (single/range/`Ctrl`-toggle, `Ctrl+A` over
  visible rows, and reconciliation by relative path across rescans and filter
  changes) and batch planning (`plan_batch_candidates`, which filters
  eligibility, deduplicates contained paths, and skips reserved entries). On
  the UI side, `FolderComparePage` tracks `multi_select_mode` explicitly so
  shading and `compare-multi-select` stay active until selection is cleared
  or replaced with a plain click, and treats `Ctrl`-click and `Space` on the
  sole selected row outside multi-select as a no-op so the `<` / `>` actions
  stay enabled. `AppWindow` serializes batch copies per tab with
  `ActiveBatchCopy` (rejecting overlapping batches and collecting per-item
  failures), exposed through the `start_planned_batch` test seam.

### 5.3 Navigation and Commit Keys

Neither pane is editable in Diff Mode, so arrow keys are free to drive hunk actions:

| Key | Action |
| --- | --- |
| `Up` / `Down` | Previous/next hunk in full diff; previous/next individual change in inspection. No wrap. With no full-diff selection, either key focuses the first hunk |
| `Right` | Accept the focused whole hunk in full diff, or only the selected individual change in inspection; update in-memory `S`, re-diff and advance |
| `Left` | Undo the last accept in memory (restores the previous `S`) |
| `Enter` (including keypad Enter) | Inspect the focused hunk or return to the full diff |
| `Esc` | Return to the full diff from inspection. In the full diff, leave Diff Mode, confirming first when changes have been accepted |

Accept All is available from the full diff toolbar. Space activates focused toolbar buttons.

Implementation note: read-only `GtkTextView` widgets would normally consume the arrow keys to move the text cursor. The window therefore installs a key controller in the capture phase that handles these keys itself while Diff Mode is shown, and the diff panes hide their cursors. These are unmodified shortcuts: combinations carrying Shift, Ctrl, Alt, Super, Hyper or Meta are left to the focused pane and the application accelerators, and Caps Lock or Num Lock do not disable the review keys. `Shift+Right` therefore does not accept a hunk and `Ctrl+Up` does not navigate.

Diff Mode is entered with `F5` or the **Review Changes (F5)** header button. The Diff Mode keys are handled in one `match` in `window/diff_actions.rs`, and the menu accelerators are listed together in `install_accels` in `window/menus.rs`. The right-aligned toolbar button is labelled **Close**, **Back** or **Confirm** depending on the view and uncommitted progress (section 5.2).

Accepts and undos only change the in-memory `S`; the baseline on disk is written once per Confirm. **Confirm** is blocked behind the save prompt when `D` is dirty, so the baseline always corresponds to a saved live document. Closing the window confirms before discarding uncommitted accepts without writing the baseline; a dirty `D` gets its save prompt first. If the baseline write fails at **Confirm**, the error is reported and Diff Mode stays open with its accepted state intact, so the user can retry or undo. Because accept-all is one undo step, it needs no confirmation dialog. The undo stack is in memory and is cleared after each successful partial Confirm. **Left** undoes one accept. In the full diff, **Esc** leaves Diff Mode: with accepted changes it first shows `Discard accepted changes?` with Cancel and Discard and End Review; the same confirmation is used before closing a window or quitting. The live document and saved baseline are not changed.

### 5.4 Hunk Application Semantics

This is the core of correctness, so it is specified precisely:

- A hunk maps a line range in `S` to a line range in `D`. Accepting replaces the `S` range with the `D` lines, preserving each line’s original line ending.
- The final-newline case is handled explicitly. A file that gains or loses a trailing newline produces a hunk on the last line, and accepting it must reproduce the exact bytes of `D`.
- Blank lines are interchangeable diff anchors. Consecutive deletion-only and insertion-only hunks separated only by unchanged blank lines are coalesced into one hunk when both sides contain non-blank changed content, so a replacement split around a blank line is accepted as one change. Paragraph replacements and blank-only insert or delete runs remain separate.
- Accepting all hunks must leave `S` byte-identical to `D`. A deterministic property test covers this: for random pairs of texts, accepting every hunk in any order, re-diffing between each, ends with `S == D`.
- **Accept All** sets `S` to the exact bytes of `D` without reconstructing them from a fresh diff. It remains one undo step.
- Review undo keeps a reversible baseline splice, the exact prior diff changes, and review focus and progress. Diff undo entries retain the changed middle of each diff vector and reverse any baseline line shift in the unchanged suffix. Undo restores the prior diff without re-diffing. The stack retains up to 64 MiB per review session, evicting oldest entries first; the newest entry is always kept.

### 5.5 Create Baseline

There is no separate commit view. The header button reflects the state of the open file:

- **Untitled document:** the button reads **Save As** on a blue (suggested-action) background and opens the Save As dialog. There is no tooltip. Once saved, the button becomes **Create Baseline**.
- **File open, no baseline yet:** the button reads **Create Baseline**. Clicking it writes `D` to the baseline store and nothing else: the user stays in the editing view and Diff Mode is not entered. The button immediately becomes **Review Changes (F5)**, disabled until the text differs from the new baseline. The document must be saved first; a dirty document gets the same Cancel / Save prompt as Confirm.
- **File open, baseline exists:** **Review Changes (F5)**, enabled while the live text differs from the baseline and disabled once they match or while Diff Mode is showing. Its `Compare with baseline` tooltip is omitted while Diff Mode is showing. `F5` still flashes **No Changes** when there is nothing to review. The window caches the baseline text and compares the measured buffer against it on the coalesced idle pass; it never recomputes the full diff just to choose the button state.

The button state is refreshed when a file is opened or saved, after a baseline is created, after the file is renamed, when the window regains focus, when Manage App… closes (in case a baseline was deleted or linked), and when an edit settles and its comparison with the baseline changes.

### 5.6 Baselines

**Manage App.** The main menu has one **Manage App…** entry (no submenu), which opens a single dialog (`ui::app_dialog`) with **Baselines**, **Appearance**, and **Behavior** tabs. It opens on **Appearance** (section 5.7) the first time it is opened in a session and remembers the last selected tab when reopened; **Appearance** combines theme selection with font family and size controls. The tabs share the dialog's toast overlay. A `GtkStackSwitcher` provides text-only tabs without placeholder icons. When the dialog closes, the main window refreshes its header button.

Orphan handling is on demand (menu: **Manage App…**, **Baselines** tab), not a launch-time step. Since breaking the association is the user’s responsibility, this is a convenience for tidying up, not a safety mechanism.

- Walks the baseline store and lists baselines whose live file no longer exists at the mirrored path, with the path and last-modified date.
- **Skips baselines whose live path is on an absent volume mount** (for example an unshared `/mnt/chromeos/...` location) and lists them separately as “location unavailable”, not as orphans. A missing folder below an existing mount point is an orphan, not an unavailable location.
- **Orphan filters.** When orphans exist, their row places **Select All** beside a spacing-0 `linked` group containing the **Folder** button and **Filter orphan paths** entry. The button uses a middle-ellipsized label capped at 40 characters: with no folder filter it reads **Folder**, while an active filter keeps `suggested-action` and relabels it with the virtual path. Its full-path tooltip is replaced or cleared from the Pango layout's ellipsized state whenever the label width changes and when the text updates, so it exists only while the path is actually truncated. The **Filter by Folder** dialog invokes its callback after closing on an accepted choice; the tab updates the filter and then puts keyboard focus on the filter entry on an idle callback, with visible focus styling and the caret at the end. The orphan heading, filter controls and orphan rows live in one scope container; the dialog's **Ctrl+A** / **Ctrl+Shift+A** handler applies only when the focused widget is inside that container (and not a text input or popover), so the same keys are untouched on the tab header, footer actions, current-document controls and copy section.
- Each orphan has a checkbox, and the **Current document** card has a checkbox when the active document already has a baseline (disabled with tooltip `Leave Diff Mode to delete this baseline` while Diff Mode is active on that tab), a compact square `+` (`suggested-action`) **Create Baseline** button matching the checkbox footprint when the document has no baseline (disabled with tooltip `Save the document before creating a baseline` for unsaved or untitled documents), or the tab's color swatch with *"Scratchpads cannot have baselines."* when a scratchpad is active. Path labels in the Baselines tab are non-focusable flat buttons (like the clickable script path in Run Script): they highlight on hover, only show full-path tooltips when ellipsized, and copy the full path on click. Actions are **Delete Selected** and **Close**.
- **Linking.** The dialog is told which document the window has open (`CurrentDocument`: a file `LinkTarget` with canonical path, current editor text, dirty flag, and Diff Mode flag; a `Scratchpad`; or an `Untitled` display name). A **Current document** section at the top shows the open document and whether linking is available: not for an untitled document or scratchpad (no path to key a baseline on), not for a document that already has a baseline (linking never replaces one), and otherwise yes. Link and Copy act immediately on a button click, with success toasts and error handling but no confirmation dialog. These buttons have no tooltips. Deletion still requires confirmation: “Live documents remain untouched.”
- **Link (move).** When linking is available, each orphan row has a **Link** button. The orphan's baseline is written under the current document's mirrored path and the old baseline is then deleted, because the old live file is gone. Live files are not touched, and no save prompt is involved: unlike Create Baseline, linking does not create a baseline from the draft, and Diff Mode already compares the baseline with the unsaved editor text.
- **Copy.** A collapsed **Copy a baseline from another file** section lists baselines whose live file still exists, with a path filter. **Copy** leaves the original in place, so both files end up with an independent baseline. This covers the common "Save As, then compare against the old file's baseline" case, which orphans nothing (Save As also offers this directly, see section 5.1). Baselines on unavailable volume mounts cannot be linked.
- **Ranking.** Both lists put baselines with the same file name first, then the most similar to the current editor text (line-based ratio from `similar`; not measured for texts or baselines above the 1 MiB cap, or for an empty document), then the most recently modified. Rows show "Same file name" and "N% similar" badges. Ranking only orders suggestions.
- The store logic is `BaselineStore::link` with `LinkMode::{Move, Copy}` (refuses a source outside the store, a self-link and an existing target baseline); ranking is `core::relink::rank`.
- Deletion is never silent and never automatic.
- The dialog explains that renamed or moved files leave their old baseline behind, and that deleting an orphan only discards a baseline.
- When the dialog closes, the main window refreshes its header button so it reflects the current baseline state.

### 5.7 Appearance

The **Appearance** tab of **Manage App…** (`ui::app_dialog::appearance_tab`) picks the application theme.

- **Hidden shortcuts.** Alt+T selects the next catalog entry; Alt+Shift+T selects the previous entry. Both wrap, suppress autorepeat and reset their held-key state on activation loss. The name is shown in a toast, the choice is remembered and open pickers follow global changes. Shortcuts remain absent from menus and keyboard hints.
- **Picker.** One plain-text `AdwActionRow` per successfully loaded theme, with a grouped check button, name, description and a two-part sample: the gutter background with a normal line number `1`, then one non-selected sample line of text. Clicking applies globally without an Apply button. Font controls retain **Apply** in the **Fonts** header (visible only while their drafts differ), while an always-visible **...** button sits in a spacing-0 `linked` box directly to the right of the **Font family** entry in the same row, joining their borders and outer corners like a split control. Load diagnostics are selectable text on the Appearance page and also go to standard error. The page explains the restart policy; there is no installation/reload control.
- **Font chooser.** The **...** button beside **Font family** opens a searchable `GtkPopover` anchored to that button. It snapshots installed Pango families on each opening, keeping only names that are a single valid `Appearance` family (no commas, within the existing family grammar and byte limit), sorted case-insensitively. Each row stacks a family-name label in the interface font above a dimmed 12pt preview line containing `The quick brown fox jumps over the lazy dog`; only the preview receives a generated per-family CSS class, so symbol and dingbat families never turn their own names into unreadable glyphs while the names and previews remain separately testable. The popover is 420 px wide, both labels ellipsize at the end, and its stylesheet provider is installed with the popover and removed on destroy. The first installed entry from the current fallback list is selected, or the first result otherwise. Search matches lowercase substrings across whitespace-separated terms; no results shows **No matching fonts** instead of the list. Choosing a row calls `core::appearance::prioritize_font_family`, which moves the chosen name to the front of the draft, removes case-insensitive duplicates and keeps the remaining fallback order and spelling; an already-first family returns the original text unchanged. The popover only edits the dialog's family draft, focuses the entry, and closes; it never touches size, applies, saves, or changes global state, so **Apply** visibility and **Restore Defaults** follow the ordinary field-change path. Rows and the search field are reachable from the keyboard; the global dialog arrow handler ignores focus inside popovers. No style, weight or size choices are offered because `Appearance` cannot represent them.
- **Owned catalog.** `core::themes::Theme` owns only ID, name, description, dark/light mode and scheme ID. `ui::theme_catalog::LoadedTheme` owns that metadata, the actual optional fallback/resolved scheme, its manager and one resolved palette. The startup catalog and current selection hold `Rc<LoadedTheme>`; callbacks capture owned clones rather than static references. Dark and Light remain built-in, in that order. The opt-in examples under `examples/themes/` are Cola & Cream, Forest Dusk, Grape Bubblegum and Slate Haze; none is embedded or installed automatically.
- **User format and ordering.** Read immediate real directories of `$XDG_DATA_HOME/based/themes`, sorted case-sensitively by OS filename ordering; ignore symlink directories, symlinked `scheme.xml` files and loose files. Each has a UTF-8 `theme.conf` (at most 64 KiB) and `scheme.xml` (at most 1 MiB). The descriptor has exactly four required keys, each once: `id`, `name`, `description`, `mode`; blank lines and whole-line `#` comments are allowed, with unquoted trimmed values, no empty/control-containing values or unknown keys. Mode is `dark`/`light`. IDs have 1–64 ASCII bytes, start with a lowercase letter and otherwise contain lowercase letters, digits or hyphens. `dark`, `light` and the `based-` prefix are reserved. The required XML scheme ID is derived as `user-<id>`. First loadable duplicate ID wins; a bad earlier XML does not reserve its ID. User entries follow the two built-ins.
- **Loading and diagnostics.** Each bundle has an isolated `StyleSchemeManager`, prepending its canonical `scheme.xml` file to default GtkSourceView search paths unless the file contains a line-number sentinel. In that case Based writes a sanitized copy to `$XDG_DATA_HOME/based/styles/<scheme-id>.xml` and loads that copy; the bundle's `scheme.xml` remains the source of truth. Parent/use-style resolution stays with GtkSourceView. The resolved scheme filename must match the file that was loaded, preventing accidental selection of another scheme with the same ID. Cross-bundle dependencies are unsupported. Missing roots are normal; other scan/descriptor errors, missing/mismatched/invalid schemes, failed parent resolution and duplicate IDs produce diagnostics and skip that user entry. Built-ins are atomically installed under `$XDG_DATA_HOME/based/styles`; failures are diagnosed and try `Adwaita-dark`/`Adwaita`, then report a missing fallback as well. Palettes always resolve from the scheme actually applied, including fallback schemes.
- **Palette.** `ui::theme_palette` resolves effective styles and honours `foreground-set`/`background-set`. Review styles `based:hunk`, `based:word`, `based:focused-hunk` and `based:focused-word` use exact foreground/background pairs, including parent/use-style inheritance. Dark standard backgrounds are respectively `#664400`, `#8a5a00`, `#702020` and `#ad3030`, with white foregrounds. Light standard backgrounds are `#fff0c2`, `#ffd477`, `#fad6d6` and `#f39a9a`, with black foregrounds. The built-in schemes include these values as a reference; user schemes may omit the review styles, and missing styles and unset/invalid/translucent fields use the matching mode-standard fallbacks, based on declared mode rather than measured editor colours. Valid explicit XML overrides take precedence in either mode. Unreadable pairs below 4.5:1 revert to their complete mode-standard pair with a diagnostic. There is no blending or opacity stacking. Each diff tag applies its own pair, including inline selected/boundary tags in inspection, overriding the editor text colour inside highlights. Preview colours come from the scheme's `text` and `line-numbers` styles. The gutter uses the normal line-number colour as-is; the sample text uses a readable contrast fallback. The custom diff renderer uses opaque markup colours, so the derived gutter opacity applies only to normal line numbers and focused rows are not dimmed twice. It follows GtkSourceView's `current-line-number` bold rule: bold unless the style explicitly sets `bold="false"`. If `line-numbers` has no foreground, or its foreground is `auto`/`NN%`, Based derives it from `current-line-number` at 50%/NN% opacity. These sentinels are stripped from the scheme before GtkSourceView loads it. The derived colour also supplies a gutter CSS override for the editor. An explicit `line-numbers` colour wins unless a sentinel is present; an inherited parent colour counts as defined when there is no sentinel. Invalid percentages fall back to `auto`. The dirty header mixes the dedicated `based:accent` style with the libadwaita header at 35%; when that style is absent, a mode-standard accent is used. The dark standard accent is `#e0b36b` and the light standard is `#b36605`; the built-in schemes include them as references. Original editor colours outside app highlights are retained; low base-text contrast is diagnosed, with no guarantee for arbitrary theme styles or all header/system combinations.
- **Applying.** `theme::apply` changes only in-memory selection, libadwaita mode, every live buffer's already-loaded scheme, CSS and DiffPage tags (full and inspection pairs). Buffers are weakly registered with pruning and identity deduplication. Listener invocation releases the registry borrow before callbacks run. Appearance changes do not alter text, dirty/read-only flags, undo or review sessions.
- **Reload policy.** Build the catalog once at startup before buffers/windows, then retain it, schemes, managers and palettes for the process lifetime. Adding, editing or removing bundles takes effect after restarting the app. No file monitoring, in-app installer or runtime rescan is introduced. Switching themes and applying fonts never rereads XML or preference files.
- **Restore Defaults.** The Appearance page's bottom-left action occupies the same position as Delete Selected on cleanup tabs, but is not destructive. Without confirmation it applies Dark and `Appearance::default()` (JetBrains Mono, Monospace; 12 pt), resets the invoking dialog's font fields and saves both preferences. Other dialogs' font drafts remain independent, while their theme pickers follow the global selection. Installed bundles and document state are untouched. Both saves are attempted independently; failures leave defaults applied in memory and produce one warning toast, otherwise a success toast is shown. Tests disable persistence along with other appearance controls.
- **Persistence.** Save `theme = <id>` under `$XDG_DATA_HOME/based/theme` on explicit selection. The last nonempty theme assignment is resolved against the loaded catalog. Missing/unreadable state or an unavailable saved ID selects Dark; unreadable state and unavailable IDs are diagnosed. Startup fallback does not rewrite preferences. Write failure still applies the selection and warns by toast. Smoke tests inject isolated theme/built-in directories and disable state-file reads and writes.

## 6. User Workflow

```
[ Launch ] -> open file(s), folder(s), or `--compare <A> <B>` via File > Open, Compare…, or command line
      |
[ Standard Editor Mode ]  edit and save D freely
      |
      |  F5 or the Review Changes button; entering does not save D. F5 is a no-op for
      |  untitled documents. The header button shows Save As for an untitled document
      |  and Create Baseline when the saved file has no baseline.
      v
[ Diff Mode: Review Changes ]   Left: D (read-only)   |   Right: S (receives accepted hunks)
      |
      +--> Up / Down            navigate hunks
      +--> Right                accept hunk into in-memory S
      +--> Left                 undo last accept in memory
      +--> Enter / Inspect      show only the selected hunk, wrapped
      +--> Esc                  leave inspection; in the full diff, confirm then leave
      +--> Confirm              save D if dirty, write S; stay if hunks remain
      +--> Close window         confirm discard of in-memory accepts (save D first if dirty)
```

To discard a change in the live text instead of accepting it, the user leaves Diff Mode and edits `D` directly. Hunk rejection is not part of Diff Mode.

## 7. Edge Cases and Decisions

- **External modification:** On window focus (including while in Diff Mode), before entering Diff Mode, and before saving to the current path, compare the file’s modification time with the last known timestamp. If it differs, compare the disk bytes with the saved text and silently adopt the timestamp if the bytes are identical. For a content change, focus and Diff Mode entry show a **Reload from Disk** / **Keep Current Text** dialog with no Cancel button; `can-close` is false, blocking Esc, outside clicks and close requests. After a real response the choose callback explicitly force-closes the dialog, since `can-close` also blocks the response buttons' automatic close. Keep preserves text and review state and continues the pending action, without acknowledging the disk modification time; the same change can prompt again on a later check. In Diff Mode the prompt warns that reloading returns to the editor and discards unconfirmed review changes, leaving the saved baseline untouched. A failed reload preserves the review session. Only a successful reload exits Diff Mode. Active Compare Files tabs and Folder Compare file-pair reviews run the same check on both compared files on window focus and tab selection, adopting unchanged-byte metadata silently and showing **Left file changed on disk**, **Right file changed on disk**, or **Both files changed on disk** with **Keep Current Text** / **Reload from Disk** (refreshing both sides on reload).
  Saving shows a separate **Cancel / Overwrite** prompt when the timestamp and bytes differ from the last-known version. The file is checked again after confirmation. A missing, unreachable or non-regular current path is unavailable, not unchanged; an in-place save is refused. The check does not lock the file. `GFileMonitor` is future work and is not relied on for `/mnt/chromeos/` locations.
- **Renamed, moved or deleted live file:** when done outside the app, the baseline is left behind. The renamed file opens with no baseline and shows **Create Baseline**, and Manage App… → Baselines can link the orphaned baseline to it (section 5.6). No automatic repair is attempted. **Rename or Move** inside the app carries the baseline along, including to another folder. **Save As** leaves the original file and baseline in place and offers to copy the baseline to the new file.
- **Baseline manually edited or deleted:** treated like any other baseline state. A deleted baseline makes the header button show **Create Baseline** again. An edited one is simply a different baseline.
- **Write failures:** if writing the baseline fails at **Confirm** (permissions, disk full, path conflict), an error is shown and Diff Mode stays open with the accepted hunks, so the user can retry or undo. The baseline on disk is only replaced by the successful single write.
- **Live file unavailable at start (absent mount):** the document is reported as unavailable. Nothing is created or deleted in the baseline store.
- **Large files:** warn above 1 MiB at open and reload; refuse above 16 MiB at open and reload, and refuse to save a buffer above 16 MiB so the app cannot create a file it would refuse to reopen.
- **Encoding and line endings:** read and write as UTF-8, preserving line endings exactly. Files containing a NUL byte are refused. Inserted breaks are normalized for uniform LF and CRLF documents (LF if there are no breaks yet), not for mixed documents. Command-line arguments use `ApplicationFlags::HANDLES_COMMAND_LINE` and `run_with_args_os` so non-UTF-8 paths survive launch and relative paths resolve against `command_line.cwd()` in both cold-start and forwarded single-instance invocations. `--compare <A> <B>` validates argument count, existence, matching kind (two regular files or two folders), and distinct canonical paths on the caller's `stderr` before dispatching to `ui::window::open_compare` without creating a window on error. `--wait` (`-w`) holds an RAII `WaitHandle` wrapping the forwarded `gio::ApplicationCommandLine` on each opened file or comparison tab (releasing it on tab detach, sole-tab in-place reset, or window close) so tools like `git difftool` and `EDITOR` wait until the reviewed tab(s) close.
- **Read Only:** A locked document can still enter Diff Mode and create a
  baseline, because those actions do not edit its text.
- **Unsaved drafts:** entering Diff Mode does not save `D`; the draft is compared as-is. Confirm and Create Baseline ask to save first (Cancel leaves both `D` and `S` untouched). Accept, Accept All and Undo operate in memory.
- **Untitled documents:** the header button reads **Save As** and is enabled, while `F5` has no effect until the document has been saved once. An untitled document counts as having unsaved changes only while it holds text, so typing into it and clearing it out again does not trigger a save prompt when closing the tab or quitting.
  A file-backed document is marked dirty immediately after an edit. On idle, `AppWindow::settle_dirty` checks GTK’s buffer character count against the saved Unicode scalar count cached by `Document`. Different counts establish that the document is dirty without fetching or comparing text in the dirty check. Equal counts use `Document::differs_from` on the text cached for the status bar. Exact equality clears the dirty flag, including after undo or manual reversion. The idle step coalesces operations such as Replace All.
- **Identical baseline:** opening Review Changes when `S == D` flashes “No Changes” on the header button for one second and does not enter Diff Mode.
- **Symlink changes:** if a symlink is retargeted, the canonical path changes and so does the baseline. This is the same accepted breakage as a rename.

## 8. Implementation Notes

- **Diff UI:** two `GtkSourceView` widgets in a homogeneous `GtkBox`, each with `GtkTextTag`s for hunk background and word-level highlights from the normal palette, plus stronger focused-hunk variants of both. Retag the buffers after every re-diff. Pane headers show the live canonical path and `Baseline`, with right-aligned local modification timestamps; the Confirm button shows the number of changes accepted since the last Confirm, for example `Confirm (3 changes)`.
- **Theme:** libadwaita follows the catalog entry's mode. Editor, full diff and inspection buffers share the entry's loaded GtkSourceView scheme; `ui::theme_palette` supplies all app highlight/preview colours and the dirty-header tint. `assets/based.css` remains embedded with font/class/tint placeholders filled by `theme::stylesheet` and reloaded in the existing provider. Built-in scheme installation and optional fallback are owned by `ui::theme_catalog`; see section 5.7 for user bundles, diagnostics and the restart-only policy.
  The same class uses `core::appearance::Appearance` for a font family list and size (defaults `JetBrains Mono, Monospace`, 12 pt). Manage App → Appearance stages font edits, including selections made with the **...** button, until **Apply** is clicked or Enter is pressed in either font field; applying affects every existing and future content view, including line numbers, without changing document text, dirty/read-only flags, undo history or diff session state. `ui::initialize` loads `$XDG_DATA_HOME/based/appearance` once, applies it before installing CSS, and no other theme/CSS operation reads state. `theme::apply_appearance` only updates memory and reloads the same CSS provider; theme changes retain these font settings. App-created smoke-test windows use defaults and disable font persistence together with theme persistence.
  `Appearance` has private fields and a validated constructor. Font families are comma-separated names containing letters, digits, spaces, hyphens or underscores, starting with a letter or underscore; no empty names are allowed, and the list is at most 256 UTF-8 bytes. The settings file stores them unquoted; the generated stylesheet quotes non-generic names so digit-leading tokens are valid CSS. Font size is an integer from 6 to 48 pt. The app-written state uses `font_family = ...` and `font_size_pt = ...` lines; invalid lines are ignored independently and the last valid value of each field wins. Missing/unreadable state means defaults. **Apply** — or Enter in either font field — saves with `core::fsutil::atomic_write`; failed persistence leaves the applied settings active and shows a warning toast. Newly opened dialogs show current settings; each dialog's font fields are drafts, and applying them replaces both global font values.
- **Save-then-continue:** Create Baseline, Confirm, Close Tab and Close
  Window are values of `core::pending::PendingAction`. Clean documents run
  the action immediately. Dirty documents get Cancel / Save for baseline
  actions and Cancel / Discard Changes / Save for close actions. Untitled
  documents get **Save As** in place of **Save**. A save to the current path
  checks for external changes before overwriting. `ExternalCheck::{Focus,
  EnterDiff}` describes what follows an external-change check. `CloseStep`
  decides what a tab needs before it can close: save or discard the draft,
  flush a dirty scratchpad, discard accepted review changes, or finish.
- **Window ownership:** A thread-local slot in `window.rs` holds one strong
  `Rc<AppWindow>`; the application's `window-removed` signal clears it.
  Canonical-path lookup is across that window's tabs. Persistent callbacks
  hold the window weakly; one-shot dialog callbacks can hold it until they
  resolve. Widget-owned callbacks use the emitter argument or a weak reference
  to avoid retaining their own widget.
- **GTK smoke test:** Scenarios run on the same GTK thread, with an optional
  feature-group filter and temporary stores. See
  [Development → Tests](development.md#tests) for the command and coverage.
- **Keyboard handling:** a Diff Mode `GtkEventControllerKey` on the main window, acting only while Diff Mode is shown, running in the capture phase (section 5.3). It yields to any visible Adwaita dialog and to focused popover menus so their input cannot reach Diff Mode. A second window-level key controller, in the bubble phase, closes the search bar on Escape after the focused widget has had its chance to handle the key, with the same dialog and popover guards.
- **Document flags:** `DocumentFlags` (`window/flags.rs`) tracks dirty and
  read-only state, external-change dialogs, and scoped buffer operations.
  `with_programmatic_load` bypasses edit tracking and line-ending normalization
  while loading. `with_inserted_line_endings` bypasses normalization when
  Add Text from File has already chosen the line endings.
- **Flash state:** temporary flashes (the header button's "No Changes" label, the copy button's checkmark, and the Open menu's error ring) use `FlashState` (`window/flash.rs`). Each flash has a generation number, and only the timer of the newest flash may end it.
- **Chromebook display:** high-DPI scaling under the container’s Wayland bridge can make fonts, window decorations and the file chooser sensitive to the real display scale.
- **Launching:** `install.sh` installs the release binary and `io.github.AverniteDF.Based.desktop` in the user's applications directory, matching the Wayland application ID. The desktop entry passes every selected file through `%F`, and its `Icon` uses the installed themed name `io.github.AverniteDF.Based`. It installs a bold blue **B** on a charcoal disc (circular artwork with transparent corners, which ChromeOS displays at full size rather than shrinking onto a white circle) in the hicolor theme, both as scalable SVG and 128-pixel PNG, under the same application ID. Icon and desktop caches are refreshed when the relevant utilities are available. `uninstall.sh` reverses the installation without touching baselines or settings.
- **Transient focus:** `window/focus.rs` restores content focus on idle when the main menu, the Open menu, the tab context menu, or any standalone/context editor popover (`DocumentTab`'s `editor_context_menu`, `editor_insert_menu`, `editor_format_menu`, `editor_trim_menu`, `editor_change_case_menu`, `editor_wrap_menu`, `editor_sort_menu`, and `editor_spelling_menu`) is dismissed without choosing an action, and after focus-neutral actions. It also restores focus when the last Adwaita dialog closes (including Cancel/Escape on save prompts and closing Manage App…). It respects an existing/new modal dialog, Find/Replace, the visible Diff Mode / Compare review pane (falling back to the visible right pane when the left side is absent), and the Folder Compare overview list or summary view. Stateless menu action activation is tracked via `focus_action_chosen` so menu closure does not override a new dialog or file chooser; actions that do not claim focus elsewhere (including actions that reuse or hide an open popover, such as the **F12** spelling actions) are listed in `FOCUS_NEUTRAL_ACTIONS`, and stateful display toggles retain GTK's default activation behavior. This uses only in-window widget focus and does not attempt to activate the application at the compositor level.
- **Dependencies:** no backend and no database. System GTK4, libadwaita, GtkSourceView 5, libspelling and Enchant-2 libraries, plus the Rust crates `gtk4`, `libadwaita`, `sourceview5`, `libspelling`, `similar` and `libc`.

## 9. Summary of Design Choices

- **Live file as source of truth:** the baseline is disposable. Losing it costs a comparison, never content.
- **Central baseline store:** one folder under XDG data, mirroring absolute paths. Project directories contain no tool artifacts.
- **One baseline per file:** a lightweight save point without history bloat.
- **Read-only live pane, catch-up baseline pane:** one mutating buffer keeps the state machine simple and the keyboard model obvious.
- **Lazy saving:** reviewing compares the live draft as-is; Confirm and Create Baseline ask to save the draft before writing the baseline.
- **Explicit persistence:** accepts stay in memory until Confirm writes the updated baseline atomically.
- **Focused, readable presentation:** a low-glare dark theme by default (with Light and optional user themes, switchable live from Manage App) and a slightly larger content font keep long editing sessions comfortable without changing the rest of the UI.
- **Plain keys in Diff Mode:** arrows drive review, Enter switches inspection, and Escape backs out one level (inspection to full diff, then Diff Mode to the editor).
- **Confirmed cleanup only:** no baseline is deleted without explicit user approval.
- **Explicit linking:** a baseline is only linked to a document by an explicit Link or Copy button click and never replaces an existing baseline. Ranking suggests; it never decides.

## 10. Possible Future Work

- Automatic re-linking: proposing a link when a document with no baseline is opened or created, or detecting moves via `GFileMonitor`. (Manual linking exists in Manage App… → Baselines.)
- Hunk rejection (revert `S` content back into `D`) from within Diff Mode.
- Optional baseline history, if the single-baseline model proves too limiting.
- A configurable baseline store location, so it can be synced or backed up independently.
- Per-window zoom (Ctrl+scroll, Ctrl+plus/minus) relative to the persisted application-wide font size, with a reset-to-default action.
