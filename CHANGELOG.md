# Changelog

All notable user-visible changes to **Based** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Opt-in `output = stream` mode, `output_field` (per-run/per-preset output mode
  selection via a `choice` field), and `monospace = true` (`text`/`multiline`
  fields) for **Run Script** metadata headers:
  - `output = stream` streams merged `stdout` and `stderr` live into a strictly
    read-only process output tab (with bold `stderr`, ANSI stripping, smart
    tail-following auto-scroll, 16 MiB head-trimming, dimmed trailing
    `--- Exited (N) ---` / `--- Stopped ---` status line, inline **Clear** /
    **Rerun** / **Stop** status-bar controls, tab reuse for named presets,
    status-bar stop support, and **Markdown Preview** once finished).
  - `output = none` runs quietly in the background, discarding `stdout` and
    buffering `stderr` silently (up to 16 MiB); if `stderr` receives content
    (or the script exits non-zero), a toast offers **Show Output** to open a
    live or finished strictly read-only `stderr` output tab, and a transient
    **View stderr** row stays available in the status-bar **Run Script**
    popover (tinting the gear icon and spinner yellow until opened or
    dismissed).
  - Graceful `SIGTERM` cancellation (500 ms before `SIGKILL`) for all scripts,
    and an updated bundled `shell-command.sh` (renamed from `run-command.sh`)
    with a monospace command box, optional working directory, and **Stream** /
    **Buffered** / **None** output selection.

### Changed

- Simplified **Run Script**'s `output` header enum to three modes — `buffered`
  (default, replacing `document`), `stream`, and `none` (replacing
  `none-unless-stderr` via the lazy `stderr` toast) — and retired the separate
  **Commands** tab in favor of **Run Script** + `shell-command.sh`.
- `output = buffered` scripts that exit cleanly with non-empty `stderr` now
  surface `stderr` the same way as `output = none` — via a warning toast with
  **Show Output** and a transient **View stderr** row in the status-bar **Run
  Script** popover opening a read-only output tab — instead of flashing only
  the first line in a fleeting info toast; bundled scripts stay silent on
  `stderr` during clean runs under Based.
- The status-bar **EOL Conversion** popover now omits no-op conversion choices,
  and the line-ending field is dimmed and disabled for read-only documents or
  documents with no line breaks.
- The Run Script dialog's script-guide button is now a document icon instead of
  the ℹ️ emoji, and built-in reference tabs (the User Guide and the script
  authoring guide) are strictly read-only like streaming script output: they
  cannot be unlocked with **Alt+R** or the **MODE** popover, though a blocked
  edit still shows the read-only warning with its entry as an inert, hint-less
  label, and **Save As** still saves an ordinary editable copy. A `scripts.md`
  file opened from disk is unaffected.

### Fixed

- Clicking a **Running…** row in the status-bar **Run Script** popover after
  the script has already finished while the popover remained open now closes
  the popover instead of starting a new run (and running rows stay visually
  frozen while the popover is open so they cannot flip into launch rows under
  the pointer). Whenever live script or pending `stderr` state diverges from an
  open **Run Script** popover, a refresh icon appears in its header (also
  triggered by **F5**) to update the popover in place without losing the
  current filter text. The popover also
  now wraps **Up**/**Down** across rows, treats **Left**/**Right** as
  near-aliases (preserving caret movement in **Filter** and stepping to a
  **View stderr** row's close button), and lets **Delete** or right-click
  dismiss **View stderr** rows.
- Strip ANSI escape sequences from captured `stdout` and `stderr` in buffered
  **Run Script** runs (output documents, summary toasts, and non-zero exit
  error dialogs) so terminal color codes no longer appear as raw escape
  characters.

## [1.0.0] - 2026-12-12

### Added

- Single-window, tabbed editor for UTF-8 plaintext and Markdown, with
  empty-untitled-tab reuse, canonical-path deduplication, literal-tab
  handling, undo/redo, word wrap, configurable fonts and Markdown Preview.
- Per-tab **Diff Mode** (`F5`): create a baseline for a saved file, then
  compare the live text against it side by side, inspect whole hunks or
  individual word-level changes, and accept changes hunk by hunk before
  confirming them into the baseline. Baselines live privately under
  `$XDG_DATA_HOME/based/baselines/`; the live file is always the source
  of truth, so a broken baseline link loses only the comparison.
- Baseline upkeep: baselines follow **Rename or Move**, can be copied on
  **Save As**, and orphaned baselines left behind by moved or deleted
  files can be reviewed, re-linked or deleted from
  **Manage App… → Baselines**.
- Optional collapsible **Folder Sidebar** (`Ctrl+B`) with lazy-loading
  directories, per-folder baseline indicators, create/rename/copy/trash
  actions and multi-selection.
- **Find and Replace** (`Ctrl+F` / `Ctrl+H`) with match-case and
  whole-word toggles, and **Find in Files** (`Ctrl+Shift+F`) over a
  folder, including unsaved edits in open tabs, with jump-to-match.
- **Run Script…** (`F9`) for local scripts whose parameters are declared
  in a `--- based-script ---` header, with named presets, pinned
  scripts, output captured in a read-only tab, and optional bubblewrap
  filesystem-write restrictions behind an explicit confirmation.
- Five persistent **Scratchpads**, a recent-documents menu, optional
  session restoration, and indentation, tab-display, wrap and autosave
  settings under **Manage App… → Behavior**.
- **Appearance** settings with bundled light/dark themes and user theme
  bundles, plus content and interface font selection.
- Atomic saves and private baseline writes, a 16 MiB limit applied
  consistently to opening, reloading, saving and baselines, and
  protection against external changes to open files.
- Built-in User Guide (`F1`), an application icon and desktop entry
  installed by `install.sh`, and a full test suite run in CI.

[Unreleased]: https://github.com/AverniteDF/based/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/AverniteDF/based/releases/tag/v1.0.0
