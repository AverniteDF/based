# Changelog

All notable user-visible changes to **Based** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Persistent shell commands in the unified **Run Command or Script** dialog
  (**Run…**, `F9`) with a **Commands** | **Scripts** header switcher
  (defaulting to **Commands**), working-directory selection, bubblewrap
  sandbox and unsandboxed trust controls, status-bar pinning, and live
  streaming into strictly read-only process output tabs (with bold `stderr`,
  dimmed trailing `--- Exited (N) ---` / `--- Stopped ---` status line, ANSI
  stripping, smart tail-following scroll, 16 MiB head-trimming, inline
  status-bar **Clear** / **Rerun** / **Stop** controls grouped with the
  status-bar launcher, tab reuse, and stop confirmation on tab close or quit),
  plus a per-command **Output** selector (**Document Tab** or **None** for
  background runs with error-only toasts).
- Opt-in `output = stream` mode, `output_field` (per-run/per-preset output mode
  selection via a `choice` field), and `monospace = true` (`text`/`multiline`
  fields) for **Run Script** metadata headers, streaming a script's `stdout`
  and `stderr` live into the same strictly read-only process output tab as
  **Run Command** (with **Clear** / **Rerun** / **Stop** controls, tab reuse
  for named presets, and status-bar stop support), along with graceful
  `SIGTERM` cancellation (500 ms before `SIGKILL`) for all scripts and an
  updated bundled `run-command.sh` supporting live streaming, stderr-only, or
  silent runs with a monospace command box and optional working directory.

### Changed

- Main menu **Run Script…** is now **Run…** (`F9`), and the status-bar
  launcher now serves both pinned commands and pinned script presets under
  **Run command or script** (`RUN COMMAND OR SCRIPT`).
- The status-bar **EOL Conversion** popover now omits no-op conversion choices,
  and the line-ending field is dimmed and disabled for read-only documents or
  documents with no line breaks.
- The Run dialog's script-guide button is now a document icon instead of the
  ℹ️ emoji, and built-in reference tabs (the User Guide and the script
  authoring guide) are strictly read-only like command output: they cannot
  be unlocked with **Alt+R** or the **MODE** popover, though a blocked edit
  still shows the read-only warning with its entry as an inert,
  hint-less label, and **Save As** still saves an ordinary editable copy.
  A `scripts.md` file opened from disk is unaffected.
- **Markdown Preview** is now available on finished command-output tabs
  (still unavailable while a command is running — the `RO` mode field is
  dimmed then, though a blocked edit still flashes the warning — and
  rerunning leaves preview), so commands whose primary output is
  Markdown can be previewed like any document.

### Fixed

- Update the open **Run Command or Script** dialog when a running command
  finishes (or stops), clearing its `▶` sidebar indicator and reverting the
  **Stop** button back to **Run**.
- Strip ANSI escape sequences from captured `stderr` in buffered **Run Script**
  runs (including `output = none-unless-stderr` documents, summary toasts, and
  non-zero exit error dialogs) so terminal color codes no longer appear as raw
  escape characters.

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
