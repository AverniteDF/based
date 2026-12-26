# Based

A single-window, tabbed Linux desktop editor for UTF-8 plaintext and Markdown
with a per-tab baseline-comparison **Diff Mode** and an optional, collapsible
folder-scoped **Folder Sidebar**. Built with Rust, GTK 4, libadwaita and
GtkSourceView 5.

The live file is always the source of truth. Each document has at most one
baseline, kept in a central folder and advanced hunk by hunk. If the
link between a file and its baseline breaks, only the comparison is lost —
never the document.

## Screenshots

**Editor** — editing a Markdown itinerary as plain text.

![Based editing a Markdown itinerary with line numbers](screenshots/based-text-editor.png)

**Review Changes** — the live document on the left and its saved baseline on
the right, with changed lines and words highlighted.

![Based Review Changes showing side-by-side differences in the itinerary](screenshots/based-text-editor-review-changes.png)

## Features

- **Single-window tabbed editing**: open multiple documents in tabs
  (`adw::TabBar` + `adw::TabView`), with automatic reuse of untouched empty
  untitled tabs and canonical-path deduplication.
- **Optional Folder Sidebar (`Ctrl+B` / `Shift+Ctrl+O`)**: collapsible
  folder-scoped directory sidebar backed by a lazy-loading tree view, hidden
  until toggled or a folder is opened.
- Plain-text editing with literal tabs, undo, search and replace, word wrap,
  line numbers and configurable content fonts. Choose **Tab** under
  **Manage App… → Behavior → Indentation Character** to type recipe tabs in Makefiles.
- A recent-documents menu on the header Open button, with up to ten file paths,
  lazy pruning and per-entry deletion.
- Five color-coded **Scratchpads** in the Open menu, with autosave and text
  that persists between launches.
- Optional tab and Folder Sidebar restoration, scratchpad autosave delay,
  and indentation and tab display settings in **Manage App… → Behavior**.
- **On-demand spelling suggestions & navigation**: choose a dictionary
  language under **Manage App… → Behavior → Spell Check Language** (off by
  default), then right-click a selected word in an editable tab for the
  **Spelling** submenu, or step through unrecognized words with
  `F12` / `Shift+F12` (`Ctrl+F12` edits the personal dictionary). Suggestions
  come from installed system dictionaries; there are no underlines or
  background checks.
- **Line sorting & formatting (`Alt+F`)**: edit indentation, trim whitespace
  (`Alt+Del` / `Alt+Backspace`), change case (`Alt+C`), wrap lines
  (`Alt+Enter`), and sort, reverse, or deduplicate lines (`Alt+S`).
- Full-path title tooltip and a right-click title menu for copying the file name
  or full path.
- **Per-tab Diff Mode (`F5`)**: compare the live file against a saved baseline,
  inspect whole hunks or individual word-level changes, and accept them one at
  a time — independently per tab.
- Baselines can be created, moved, copied and re-linked when files move on disk.
- Atomic saves and private, atomic baseline writes. Live-file saves can fall
  back to a direct write on shared folders that reject sibling renames.
- Light and dark themes (**Based Dark** / **Based Light**) plus user theme
  bundles.
- **Find in Files… (`Ctrl+Shift+F`)**: search a folder (defaulting to the open
  Folder Sidebar folder, then the active tab's folder) with or without its subfolders,
  including unsaved edits in open tabs, and jump to results.
- **Run Script… (`F9`)**: run local scripts with a dynamic parameter form
  defined in a `--- based-script ---` comment header (supporting buffered
  editable documents, live streaming read-only output tabs with **Stop** /
  **Rerun** controls, or quiet background runs with on-demand `stderr` output),
  with optional bubblewrap (`bwrap`) filesystem write restrictions and
  status-bar pinning. Run trusted scripts only.
- Explicit protection against external file changes and oversized or binary
  files. The 16 MiB limit applies to opening, reloading, saving and baselines,
  so the app cannot create a file it would refuse to reopen.

## Requirements

- Rust **1.92 or newer**, installed with [rustup](https://rustup.rs).
  Debian trixie’s packaged Rust is 1.85; the GTK bindings need a newer toolchain.
- GTK **4.18+**, libadwaita **1.7+**, GtkSourceView **5.16+** and
  libspelling **0.4+** development packages. Debian 13 (trixie) is the
  reference environment. Ubuntu 24.04 is too old.
  Spell-check languages come from installed system dictionaries
  (`hunspell-<language>` or `aspell-<language>` packages).

On Debian 13:

```sh
sudo apt install build-essential pkg-config \
  libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev libspelling-1-dev
```

## Install

From a checkout:

```sh
./install.sh
```

The installer builds with `cargo install --locked`, installs the binary with
Cargo (normally under `~/.cargo/bin/based`), places the desktop entry, icons
and example scripts under `$XDG_DATA_HOME`, and checks the Rust and GTK
versions first. To remove it:

```sh
./uninstall.sh
```

Baselines, scratchpads and settings under `$XDG_DATA_HOME/based` are left alone.

On ChromeOS, the launcher caches a Linux app's icon and does not refetch it
when the icon files alone are replaced. `./install.sh` detects an icon
change and briefly removes and recreates the desktop entry so the new icon
is picked up. If you replaced the icon files by hand and the launcher still
shows the old icon, delete the installed desktop entry (by default
`~/.local/share/applications/io.github.AverniteDF.Based.desktop`), wait
until Based disappears from the launcher, and run `./install.sh` again.

Distribution builds can be made about a third smaller with stripping and fat
LTO; see [Production builds](docs/development.md#production-builds).

To run a development build:

```sh
cargo run --release -- /path/to/folder /path/to/notes.md
```

To compare two files or two folders directly from a terminal, script, or
`git difftool`:

```sh
based --compare /path/to/left /path/to/right
```

Relative paths are resolved against the caller's working directory (including
when forwarding to an already-running Based window). Pass `--wait` (`-w`) to
keep the command running until the opened tab(s) close (works with both
`--compare` and positional files, such as `EDITOR="based --wait"` or
`git difftool` / `--dir-diff`):

```sh
git difftool --no-prompt --extcmd='based --wait --compare'
```

## Quick start

- **Ctrl+N** opens a new untitled tab (available even while another tab is in
  Diff Mode).
- **Ctrl+O** opens the file chooser; the header Open button opens a menu with a
  path field, **Browse…**, up to ten recent files and five scratchpads. Opening a file reuses an
  untouched empty untitled tab or creates a new tab. Opening a file that is
  already open in another tab focuses that tab; reopening the active tab's own
  file reloads it from disk.
- **Ctrl+B** toggles the optional Folder Sidebar; **Shift+Ctrl+O** opens
  a folder in the sidebar. Passing a directory on the command line also opens
  it in the sidebar.
- **Ctrl+S** saves. **Ctrl+Shift+S** saves as, except while the active tab is in
  Diff Mode.
- Save a file and click **Create Baseline** to capture its starting point.
  After editing, press **F5** or click **Review Changes (F5)** to compare with
  that baseline. **Accept** stages a change; **Confirm** saves it to the baseline.
- **Ctrl+W** closes the active tab (closing the last tab opens a fresh empty
  untitled tab). **Ctrl+Q** quits, stepping sequentially through any dirty tabs
  or tabs with uncommitted accepted review changes.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+N` | New tab |
| `Ctrl+O` / `Alt+O` | Open file in a tab / toggle Open File menu |
| `Shift+Ctrl+O` | Open folder in Folder Sidebar |
| `Ctrl+B` / `Alt+B` | Toggle Folder Sidebar / toggle Folder popover |
| `Ctrl+Alt+B` | Open Folder dialog (path entry, Browse…, recent folders) |
| `Ctrl+Alt+Up` | Move Folder Sidebar to parent folder (when sidebar is open) |
| `Ctrl+S` / `Ctrl+Shift+S` | Save / Save As |
| `F2` | Rename or Move |
| `Ctrl+R` | Reload from Disk |
| `Ctrl+,` | Manage App… |
| `F5` | Review Changes (Diff Mode) |
| `F9` | Run Script… |
| `Ctrl+T` | Open Terminal |
| `Ctrl+F` / `Ctrl+H` | Find / Replace |
| `Ctrl+Shift+F` | Find in Files… |
| `F3` / `Shift+F3` | Next / Previous match |
| `F12` / `Shift+F12` | Next / Previous unrecognized word (when spell check is enabled) |
| `Ctrl+F12` | Edit Personal Dictionary |
| `Ctrl+Space` / `Ctrl+Shift+Space` | Next / Previous advertised whitespace issue (hold Alt for the secondary type) |
| `Alt+Space` / `Alt+Shift+Space` | Add / Remove 1 Space, skipping truly empty lines (multi-line selection) |
| `Ctrl+G` / `Ctrl+L` | Go to Line |
| `Ctrl+]` / `Ctrl+[` | Double / Halve indentation |
| `Ctrl+.` / `Alt+.` | Insert Emoji / Insert Symbol… |
| `Alt+I` / `Alt+Ins` | Open the Insert menu |
| `Alt+F` | Open the Format menu |
| `Alt+Del` / `Alt+Backspace` | Open Trim Whitespace menu / trim trailing whitespace directly |
| `Alt+C` / `Alt+Enter` / `Alt+S` | Open Change Case / Wrap Lines / Sort menu |
| `Alt+Z` / `Alt+W` | Toggle word wrap |
| `Alt+P` / `Ctrl+Shift+M` | Toggle Markdown Preview |
| `Alt+R` | Toggle Read Only |
| `F11` | Toggle Fullscreen |
| `F1` | Open built-in User Guide |
| `Ctrl+Tab` / `Ctrl+Page_Down` | Next tab |
| `Ctrl+Shift+Tab` / `Ctrl+Page_Up` | Previous tab |
| `Alt+Page_Up` / `Alt+Page_Down` | Go Back / Go Forward through visited tabs |
| `Alt+<` / `Alt+>` | Go Back / Go Forward while the tab-history buttons are shown |
| `Ctrl+W` / `Ctrl+Q` | Close Tab / Quit |
| `Up` / `Down` | Previous / next hunk or change (Diff Mode) |
| `Right` / `Left` | Accept / undo the focused change (Diff Mode) |
| `Enter` | Inspect the focused hunk, or return to the full diff (Diff Mode) |
| `Esc` | Close Find/Replace; leave inspection; in the full diff, leave Diff Mode, confirming first when changes have been accepted |

Save As and Rename or Move are disabled while the active tab is in Review
Changes; New File and Open File remain available so you can open other tabs.

## Documentation

- [Using Based](docs/usage.md) — the full editor, tabs, Explorer, Diff Mode and
  appearance behaviour.
- [Writing Scripts](docs/scripts.md) — full specification for authoring Run
  Script (`F9`) scripts.
- [Design](docs/design.md) — architecture, invariants and product decisions.
- [Development](docs/development.md) — module layout, tests and CI.
- [Releasing](docs/releasing.md) — versioning, release checks and publishing.
- [Changelog](CHANGELOG.md)
- [GitHub repository](https://github.com/AverniteDF/based)

## License

MIT. See [LICENSE](LICENSE).
