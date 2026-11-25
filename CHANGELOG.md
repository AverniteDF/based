# Changelog

All notable user-visible changes to **Based** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.0.0] - 2026-11-25

### Added

- Initial release of **Based** (`io.github.AverniteDF.Based`), a single-window,
  tabbed Linux desktop editor for UTF-8 plaintext and Markdown with per-tab
  baseline-comparison Diff Mode.
- Tabbed document model (`adw::TabBar` + `adw::TabView`) with `Ctrl+N` / `Ctrl+O`
  opening new tabs (or reusing an untouched empty untitled tab), canonical-path
  deduplication, `Ctrl+Tab` / `Ctrl+Page_Down` and `Ctrl+Shift+Tab` /
  `Ctrl+Page_Up` tab navigation, and `Ctrl+W` close-tab handling.
- Per-tab lazily instantiated Diff Mode (`F5`) with whole-hunk and inline
  word-level inspection, keeping `New File` and `Open File` enabled while
  locking `Save As` and `Rename or Move` on reviewing tabs.
- Sequential tab-by-tab confirmation when quitting (`Ctrl+Q`) or closing the
  window with dirty tabs or uncommitted accepted review changes.
- Optional, collapsible folder-scoped File Explorer sidebar (`Ctrl+B` to toggle,
  `Ctrl+Shift+O` or CLI folder arguments to open) backed by a lazy-loading
  `gtk::TreeListModel` / `gtk::ListView` with Show Hidden Files, Refresh, and
  active-tab highlighting.
- Plain-text editing with no tab characters, undo, Find/Replace, Find in Files
  (`Ctrl+Shift+F`, defaulting to the open Explorer folder), Run Script (`F6`,
  `--- based-script ---` / `BASED_*`), indentation & whitespace tools, EOL
  conversion, atomic saves, private baseline snapshots, and **Based Dark** /
  **Based Light** plus user theme bundles under `$XDG_DATA_HOME/based/`.
