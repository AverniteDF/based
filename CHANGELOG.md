# Changelog

All notable user-visible changes to **Based** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.5.0] - 2026-12-11

### Added

- Added **Alt+R** to toggle **Read Only**. The status-bar mode popover's
  **Read Only** item is now a custom toggle row showing the **Alt+R** hint
  and a checkmark after the label while read-only is on, matching **Word
  Wrap** in the main menu.
- Added a **MODE** header to the status-bar mode popover and a **Markdown
  Preview** toggle row below **Read Only** (header and row omitted from
  the read-only warning form). Clicking the **Markdown Preview** label in
  preview's status bar now exits Markdown Preview.

### Changed

- Changed the tab-overflow jump list's separator to have 2px of padding
  above and below it, separating the swatches from the tab filenames
  a little more.
- Changed the **Unsynced baselines** popover's rows to match the other
  status-bar menus: native height with standard text inset, and no
  gaps between rows.
- Changed Folder Sidebar tree rows to sit directly against each other
  instead of leaving a 2px gap with no hover highlight between them.
- Changed the custom toggle rows in menus (the status-bar **MODE**
  popover, and the **Word Wrap** and **Folder Sidebar** rows in the main
  menu) to use the same row height as native menu items, so they line
  up with neighbouring rows instead of sitting shorter.
- Changed keyboard focus outlines everywhere to one faint, snappy
  style: menu items and dialog script rows dropped from 70% accent to
  Adwaita's 50%, custom button rows in menu popovers (such as the
  **Unsynced baselines** rows, **Orphaned presets** rows, and **Wrap
  Lines** width controls) joined them, and buttons, list rows
  (including entry rows and the Run Script script lists), entries,
  switches, check buttons, and scale sliders no longer fade over
  200ms — red error-on-invalid-entry and green duplicate-path rings
  snap too. The tab-overflow jump list keeps its document-accent
  colour, now snappy like everything else; popover open/close
  transitions are unchanged for now.
- Changed the tab-overflow jump list's internal separator to drop the
  extra menu margins around it, leaving only its regular row spacing.
- Standardized headed popover spacing at 6px above and below the
  separator: **Unsynced baselines** and **Run Script** headers sit a
  touch further from their separators (with matching space below), and
  the status-bar **EOL Conversion** and **MODE** separators use standard
  menu spacing instead of the status bar's shrunk margins.
- Changed the Folder Sidebar folder popover and the status-bar whitespace
  popover to use standalone-menu padding instead of the generic popover
  padding.
- Changed custom rows in menu popovers (the **Open File** menu's path
  field and **Scratchpads** row, and the tab-overflow jump list) to drop
  their extra edge margins so they line up with the other menu rows.
- Changed the Folder Sidebar **Search** and **Trash** popovers to use
  standalone-menu padding instead of the generic popover padding, matching
  the Run Script popovers.
- Changed clickable paths in **Manage App… → Baselines** and **Run Script** to
  highlight on hover with the default arrow cursor, matching other buttons; the
  Baselines highlight is stronger so it reads clearly on the card background.
- Changed similarity badges in **Manage App… → Baselines** to show in green at
  80% similarity or higher.
- Changed the Explorer diffs, pinned-scripts, and orphaned-presets popovers to
  show caption headers (**Unsynced baselines**, **Run Script**, and
  **Orphaned presets**) with standalone-menu padding, since their icon-only
  anchors do not name their contents while open.
- Changed the status-bar **EOL Conversion** popover to show a caption header
  (**EOL Conversion**), matching the **Run Script** popover.
- Changed custom action popovers in **Run Script** (script actions, presets,
  install lists, and the writable-folder picker) and the Explorer item menus
  to use standalone-menu padding and spacing instead of the much fatter
  generic popover padding.
- Changed error and empty-state messages that said “snapshot” or “snapshot
  store” to say “baseline” or “baseline store”, matching the rest of the
  user interface.
- Changed the **Markdown Preview** shortcut from **Alt+V** to **Alt+P**,
  removed **Markdown Preview** from the tab header context menu (it remains
  in the status-bar **MODE** popover, with preview's status-bar label
  exiting preview), and made the preview toggle work for any tab, not only
  `.md`/`.markdown` files. Shortened the mode field's tooltip from
  **Editing mode** to **Mode**.

### Fixed

- Fixed **F2** in the Folder Sidebar opening the active tab's rename
  dialog instead of renaming the selected sidebar item, and fixed dialogs
  opened from the sidebar (such as rename) moving keyboard focus to the
  active tab on close instead of returning it to the sidebar row.

## [1.4.0] - 2026-12-10

### Added

- Added the ability to delete or create the current document's baseline from
  **Manage App… → Baselines**: promoted **Current document** to a section header
  above a matching card with a selection checkbox when a baseline exists
  (disabled with tooltip `Leave Diff Mode to delete this baseline` while Diff
  Mode is active), a matching-size square **+** **Create Baseline** button when
  none exists (disabled with tooltip `Save the document to create a baseline`
  for unsaved or untitled documents), or the tab's color swatch for scratchpads,
  with caption-sized status notes and full-path tooltips only on truncated paths.
- Added a conditional orphaned-presets status bar indicator (`× <n>` with a
  yellow sad-face icon) at the bottom of the **Run Script** sidebar (shown only
  when saved presets point to missing script files) that opens a popover listing
  orphaned presets and displays a read-only summary in the right pane to rename,
  link, or delete them.

### Changed

- Changed path labels in **Manage App… → Baselines** from selectable text to
  clickable labels that copy the full path to the clipboard on click.

### Fixed

- Fixed a redundant `/` separator immediately after the root `/` segment in the
  file/folder chooser breadcrumb bar.
- Fixed a brief **Scanning baselines…** flicker in **Manage App… → Baselines**
  after creating, linking, or deleting a baseline by only showing the scanning
  placeholder when a background scan takes longer than 150 ms.
- Fixed renaming or moving a script file (or a folder containing scripts) via
  the Folder Sidebar or **Rename or Move…** leaving its **Run Script** presets,
  drafts, and status-bar pins orphaned at the old path.
- Fixed **Run Script** form sections that start hidden (when all of their fields
  are hidden by `visible_when`) failing to reappear dynamically when a field or
  section diagnostic inside them becomes visible.
- Fixed **Run Script → Install script** leaving saved presets, active preset
  selection, form drafts, and pinned status-bar entries behind on the browsed
  source path; installing an external script now moves that state to the newly
  installed copy (merging with any leftover destination presets, with incoming
  presets taking precedence on name collisions).
- Fixed the ChromeOS launcher keeping an outdated Based icon after an icon
  update: `install.sh` now detects an icon change and briefly removes and
  recreates the desktop entry so ChromeOS refetches the new icon.

## [1.3.0] - 2026-12-09

### Added

- Added a **Wrap Lines** submenu (under **Format**) in the editor right-click
  menu with an inline **Max Width** row (session-remembered positive width,
  applied on click or Enter) and **Unwrap** for undoable plain-text paragraph
  hard-wrapping and unwrapping across the selected lines or whole document.
- Added a **Reload** (`Ctrl+R`) action to the main menu's File section to
  reload the active file-backed tab from disk (disabled for untitled tabs,
  scratchpads, and Diff Mode).
- Added `Alt+I` / `Alt+Ins`, `Alt+F`, `Alt+Del` / `Alt+Backspace`, `Alt+C`, and
  `Alt+Enter` in editable editor tabs to open standalone **Insert**, **Format**,
  **Trim Whitespace**, **Change Case**, and **Wrap Lines** menus at the caret (each
  with a left-aligned caption header and no back row), showed `Alt+I`, `Alt+F`,
  `Alt+Del`, `Alt+C`, and `Alt+Enter` hint pills on the corresponding submenu
  header rows, and disabled the **Insert** submenu heading in read-only mode to
  match **Format**.
- Added **Reinstall presets** to the Run Script sidebar context menu for
  installed bundled scripts with missing or modified bundled presets (restoring
  missing presets immediately and confirming before overwriting each modified
  one), and updated the Run Script header **Install** menu to seed missing
  bundled presets (and `$XDG_DATA_HOME/based/docs/scripts.md` when referenced)
  when installing a bundled script.

### Changed

- Grouped **Edit Indentation**, **Trim Whitespace**, **Change Case**, and
  **Wrap Lines** under a **Format** submenu in the editor right-click menu.
- Moved the toggle checkmarks for **Word Wrap** and **Folder Sidebar** in the
  main menu (and **Markdown Preview** in the tab header menu) next to their
  labels, keeping all menu rows flush-left and keyboard shortcuts flush-right at
  a consistent font size.

### Fixed

- Suppressed sidebar script status and missing-dependency tooltips in **Run
  Script** while a row's context menu popover is open.
- Populated the Run Script sidebar context menu and header **Install** popover
  before GTK presents them and suppressed spurious initial hover highlighting so
  they open cleanly without flickering out of position.

## [1.2.0] - 2026-12-08

### Changed

- Extended `Left` / `Right` keyboard navigation (aliasing `Up` / `Down`) to all
  action-menu popovers, with `Right` opening a focused submenu and `Left` on a
  submenu's topmost back row closing it.
- Omitted **Markdown Preview** from the tab header context menu while Review
  Changes mode is active on that tab.
- Renamed the status bar `INS`/`OVR`/`RO` field tooltip from **Read-only mode**
  to **Editing mode**.
- Updated the Run Script **Presets** button to show the currently loaded preset's
  name (with a `• ` dirty marker when modified, persisted across restarts),
  highlighted the active preset in the popover list, pinned the script title,
  path, and **Presets** button above the scrollable form, limited multiline/list
  mouse-wheel scrolling to focused fields, made the Run Script footer bar span
  the full dialog width with even padding, and bound `Ctrl+S` in the dialog to
  save the active preset (or open the popover to save a new one when none is
  loaded).

### Fixed

- Prevented spurious hover highlighting on the bottom row of the Folder Sidebar's
  **Unsynced baselines** popover when it is first opened with a stationary
  pointer.
- Suppressed tooltips on status-bar fields (**Editing mode**, **Convert line
  endings**, whitespace indicator, Folder Sidebar baselines, **Search**, and
  **Trash**) and Run Script's writable-folder button while their popovers are
  open so tooltips do not obscure the popover.
- Dismissing a context menu in Review Changes panes or Markdown Preview (such as
  after choosing **Select All**) now returns keyboard focus to the text view
  rather than its enclosing `ScrolledWindow`, so pressing **Menu** or
  **Shift+F10** again reliably reopens the context menu.
- Matched the height of the editor status bar's **Run script** button to the
  rest of the status bar (sizing its running spinner to 14 px alongside the gear
  icon) so the editor status bar stays flush with the Folder Sidebar and Review
  Changes status bars.
- Populated the Run Script **Presets** popover before GTK presents it and
  suppressed spurious initial hover highlighting on its rows so it opens cleanly
  without flickering out of position.

## [1.1.0] - 2026-12-07

### Added

- **Alt+right-click** and **Alt+Menu** in the active tab's editor, Markdown
  Preview, or Diff Mode view open the active tab's header menu at the pointer
  or caret.
- Added a **Change Case** submenu (**All Upper Case**, **All Lower Case**,
  **Invert Case**, **Title Case**) to the editor's right-click context menu
  (operating on the selection, or on the whole document when nothing is
  selected).

### Changed

- Removed file/folder row drag-and-drop from the Folder Sidebar; use **Cut** /
  **Paste** (`Ctrl+X` / `Ctrl+V`) or **Rename or Move…** (`F2`) to move items
  (dropping files from an external file manager onto the tab bar or editor area
  still opens them).
- Replaced the default right-click menu in Review Changes panes and Markdown
  Preview with a read-only **Copy** / **Select All** context menu (removing
  GtkSourceView's inapplicable **Change Case** submenu) with standard popover
  keyboard navigation (**Menu** / **Shift+F10**, **Up**/**Down**, **Home**/**End**,
  **Enter**/**Space**, **Esc**), and disabled **Select All** across editor and
  read-only context menus when the entire document is already selected.

## [1.0.1] - 2026-12-06

### Changed

- Opening any dialog now immediately shows the focus outline on its initial
  focused control (whether opened by mouse click or keyboard shortcut).
- Shortened the Folder Sidebar’s **Move to Trash** and batch **Delete
  Permanently** labels and the **Inspect** and **Accept** tooltips in Review Changes.
- Pressing **Esc** in the Folder Sidebar now cascades through cancelling a
  pending Cut, exiting checkmark mode / collapsing a multi-selection to the
  focused row, and clearing the selection while returning keyboard focus to the
  active editor (or active tab content) without hiding the sidebar; moving focus
  away from the sidebar to the editor, Find bar, Markdown Preview, or Diff Mode
  also clears the sidebar selection.

### Fixed

- Context and action-menu popovers across the app (main menu, top bar title,
  document tab header, editor context menu, status-bar EOL and `INS`/`OVR`/`RO`
  menus, Folder Sidebar menus/popovers, Run Script popovers, and copy-path
  context menus) follow the shared popover keyboard navigation convention:
  visibly focusing the initial enabled item (or input entry) with a focus
  outline when opened, keeping pointer hover independent from keyboard focus,
  supporting **Up**/**Down** with wraparound, **Home**/**End**,
  **Enter**/**Space**, and **Esc**, and opening context menus via the **Menu**
  key or **Shift+F10** on focused items (including scripts in Run Script's
  sidebar).
- Review Changes leaves navigation keys to the Folder Sidebar when its file tree
  has focus.
- Pressing **Left** or **Right** while a document tab header's context menu is
  open now navigates menu items like **Up** and **Down** (with wraparound)
  instead of switching the active tab, and navigating across mixed menu sections
  no longer leaves a lingering hover-style highlight on menu rows.

## [1.0.0] - 2026-12-05

### Added

- Initial release of **Based**: a single-window, tabbed Linux editor for UTF-8
  plaintext and Markdown, with literal tabs, per-tab baseline review, and an
  optional Folder Sidebar.

- **Alt+<** and **Alt+>** navigate back and forward while the Alt-revealed
  tab-history buttons are shown.

- `coding-project-report.py` now includes a **UI/UX** focus option to review
  user workflows, discoverability, accessibility, interaction ergonomics, error
  and empty states, and interface/copy consistency.

- `coding-project-report.py` now includes an **Add project files as inline
  attachments** toggle (unchecked by default) to switch between agentic
  workspace prompts (omitting file attachments, hiding **Files and Folders** and
  **Source Options**, and showing a character/token summary toast) and classic
  packed LLM chat prompts. Run Script also automatically hides any form section
  whose fields are all hidden and that has no visible section diagnostic.

- Run Script `slider` and `int` controls now use **Up**/**Down** arrow keys to
  navigate focus to adjacent form fields instead of adjusting their values
  (**Left**/**Right** continue to adjust sliders; `int` fields restrict input to
  digits plus a leading `-` when `min < 0`, and step by ±1 on **+**/**-** when
  `min >= 0`), and `multiline` / `list` text boxes move focus out on
  **Up**/**Down** when the cursor is on the first or last visual line with no
  selection.

- Run Script `paths` (**Files and Folders**) widgets now support full keyboard
  navigation: focusable rows, **Up**/**Down** traversal between rows, the bottom
  action bar, and adjacent form fields, **Left**/**Right** traversal across row
  controls and the action bar (leaving the path entry only at the start or end),
  **Enter**/**F2** to edit a focused row in place, **Delete**/**BackSpace** to
  remove it, and **Space** to toggle Include/Exclude on path rows.

- Run Script `paths` fields now support unified **Include** / **Exclude**
  filtering via `excludes = true` or `exclude_arg = <flag>`, adding an
  **Include** / **Exclude** mode toggle beside the path entry (switching the
  placeholder to `Enter path or glob to skip` and the pickers to **− File…** /
  **− Folder…**), green eye / red eye-with-slash row indicators (clickable on
  existing paths to flip Include ↔ Exclude), `glob` / `pattern` tags on
  non-path exclude entries (highlighted yellow with a `No matches` tooltip
  when a pattern matches no included files or folders), inline editing via double-click or right-click → **Edit**, and
  `BASED_INPUT_<ID>_EXCLUDE`. The bundled `prompt-packer.py`,
  `coding-project-report.py`, and `create-archive.sh` scripts now use this
  unified widget instead of a separate **Exclude Patterns** field and support
  excluding absolute paths picked via the file/folder chooser.

- **Manage App… → Behavior** now includes a **Tabs** section with a **Sort
  tabs alphabetically** toggle (off by default) that keeps open scratchpads at
  the start in fixed color order, sorts named tabs case-insensitively by
  display name (ignoring change markers, tie-breaking same-named files by
  path), keeps plain **Untitled** tabs at the end, and disables manual tab
  reordering while enabled.

- Run Script’s sidebar context menu now offers **Reinstall script** (with
  confirmation) when an installed script’s filename matches a bundled script
  whose contents differ, and an **Install** menu button appears beside
  **Browse…** in the header bar whenever any bundled scripts are missing.

- **Manage App… → Appearance** now includes a **Highlight current line**
  toggle under **Editor** (off by default) to turn the editor’s current-line
  background shading on or off without affecting line-number highlighting.

- Toggle a native, read-only monospace **Markdown Preview** (`Alt+V`,
  `Ctrl+Shift+M`, or tab header context menu) on any `.md` or `.markdown` tab, rendering headings, emphasis, strikethrough, lists, task
  lists, blockquotes, code blocks, horizontal rules, GFM tables, and clickable
  links, with in-preview **Find** (`Ctrl+F`) and text copying. Built-in
  reference docs (**User Guide** on `F1` and Run Script's `scripts.md`) now
  open in Markdown Preview by default while still allowing toggling to raw
  source.

- Open a built-in **User Guide** (`F1` or from the main menu above **About
  Based**) as a clean, read-only `User Guide.md` tab covering Getting Started
  and keyboard shortcuts.

- Toggle **Fullscreen** with **F11**.

- When a selection spans multiple lines, pressing **Space** or **Shift+Space**
  performs a lossless single-space indent or outdent on the touched lines
  regardless of **Indentation Character** or **Spaces per Indent**, and the
  **Edit Indentation** context submenu reveals **Add Space** (`Space`),
  **Remove Space** (`Shift+Space`), **Increase** (`Tab`), and **Decrease**
  (`Shift+Tab`) above **Double** (`Ctrl+]`) and **Halve** (`Ctrl+[`). Outside
  multi-line selections, **Edit Indentation** lists **Double** (`Ctrl+]`) and
  **Halve** (`Ctrl+[`). **Tab** and **Shift+Tab** are now also strictly
  lossless: **Tab** includes truly empty lines in selections, and **Shift+Tab**
  silently aborts if any participating line (including a single line or an
  empty line inside a selection) lacks a full step.

- Retrace open-tab visits (files, untitled tabs, and scratchpads) with **Go
  Back** (`Alt+PgUp`), **Go Forward** (`Alt+PgDn`), mouse Back/Forward side
  buttons, or Back/Forward icon buttons revealed in the top-right corner of the
  active editor area while holding **Alt**. History is bounded and
  session-only, keeps each tab’s latest caret and scroll position, skips closed
  tabs and tabs in Diff Mode, and is unavailable while the active tab is in
  Diff Mode.

- The editor’s context menu now groups **Emoji**, **Symbol…** (`Alt+.`),
  **File Path…**, **Folder Path…**, and **Text from File…** under a top-level
  **Insert** submenu. **Symbol…** opens a paged 4×4 picker of common printable
  symbols with a category dropdown and disabled placeholder slots to keep the
  dialog size steady.

- Right-click a file-backed row in the tab switcher to copy its full path and
  show a **Copied full path** toast.

- When the tab bar requires scrolling, its context menu lists open tabs
  alphabetically. Same-named files show their folders on a second line, and
  open scratchpads share a full-width swatch row. Single-line titles are
  vertically centered, and the active tab is highlighted.

- Right-click the whitespace indicator to open its find menu when two or
  more actions are available. The indicator tooltip is hidden while the
  menu is open.

- **Behavior** has a **Restore Defaults** and **Close** footer. In both
  **Behavior** and **Appearance**, **Restore Defaults** is disabled when
  the tab is already at its defaults.

- The editor’s whitespace indicator uses a red or yellow `◪` for mixed
  indentation or whitespace and retains `■` for the other states. Hold Alt
  to reveal the next find, or to list all available finds when at least two
  are hidden. Each row shows its indicator symbol, and the popover stays
  open after a find while Alt is held.

- **Manage App… → Behavior** now offers **Auto Indentation**, **Indentation
  Character**, **Spaces per Indent**, and **Tab Width**. Insertion and display
  widths are independent and both default to two.

- Run Script recognizes declared sibling file dependencies, marks missing
  files in the script list, and blocks affected scripts and pinned presets.

- Run Script forms can group fields, display labeled slider values, and use
  live rules to show, enable, require, or validate fields. Pinned presets use
  the same validation. The bundled **Coding Project Report** script uses these
  features to prepare a Markdown review prompt for selected project files.
  Section headings and field labels have extra spacing for easier scanning.

- Added **Manage App… → Behavior** settings for remembering open tabs and the
  Folder Sidebar between sessions, and for changing the scratchpad autosave delay.

- Added five color-coded scratchpads at the bottom of the Open File menu,
  with swatch-only buttons and tabs. Their text is saved automatically and
  can be reopened by color after quitting.

- Added a `▲` tab title indicator for accepted changes awaiting confirmation
  in Diff Mode. It appears before the `●` for unsaved document text when both
  apply.

- Added a Run Script sidebar context menu for installing, making executable,
  or deleting scripts (with options to keep or delete saved presets).
  Right-clicking a row selects it and opens the menu. A red square marks
  non-executable scripts and a yellow dot marks executable scripts that aren't
  installed.

- Added **Open folder in sidebar** at the end of saved tabs' context menus.
  It opens the containing folder without switching tabs and is omitted if
  the sidebar is already open at that folder.
- Added **Open Terminal** (`Ctrl+T`) below **Run Script…** in the main menu and
  **Open in Terminal** in the sidebar's folder-row and Folder button context
  menus. These actions open ChromeOS Terminal in the requested folder.
- Added a **Search** button (`system-search-symbolic`) to
  the left of **Hidden Files** in the Folder Sidebar status bar that opens a
  sortable, filterable table popover (**Name**, **Location**, **Size**,
  **Modified**, grouping folders before files) with clickable top path
  breadcrumbs, a pinned `..` parent-folder row, a bold **Sync Sidebar** button
  (disabled when already at the sidebar's root),
  and a session-remembered **Recursive** checkbox (defaulting to off; skipping
  common VCS/build folders when enabled unless browsed directly), where
  left-clicking files opens them in tabs, left-clicking folders, `..`,
  breadcrumbs, or nested **Location** cells navigates in-place inside the
  popover, and right-clicking any item, location, or breadcrumb (as well as
  breadcrumbs and child subdirectories in the Folder button popover) copies its
  full path.
- Added right-click **Copy file name** / **Copy folder name** and **Copy full
  path** context menus across the Folder Sidebar top-bar folder button, Open
  Folder dialog recent folders, Find in Files results, Manage App Baseline
  Snapshots rows, and Run Script `paths` rows (suppressing originating widget
  tooltips while open), direct right-click full-path copy (keeping the popover
  open, with a toast) on Open File recent documents, Folder Sidebar popover
  recent folders, and Diffs popover rows, and an ellipsis-only full-path
  tooltip on Open File recent document rows.
- Added **Pinned Script Presets**: a pin toggle (`view-pin-symbolic`) beside
  each preset in Run Script's **Presets** popover pins script-preset pairs to a
  clickable gear icon (`Run script`) in the editor status bar (shown only when
  at least one preset is pinned, swapping to an animated spinner while a pinned
  script is running), with a live filter input at the bottom; left-clicking a
  row runs the preset (or cancels a running preset) and right-clicking opens it
  in Run Script.
- Added **Create Archive** (`examples/scripts/create-archive.sh`), a pure-Bash
  + `tar` bundled Run Script example demonstrating `sandbox = writable-dir` and
  `BASED_WRITABLE_DIR` to create `.tar.gz`, `.tar.xz`, or `.tar` archives with
  configurable `strftime` / `{sec}` timestamping, glob exclusions, and the
  executed `tar` command recorded in the Markdown report; upgraded
  the Run Script writable-folder button to a popover with **Enter a path**,
  **Browse…**, and recent folders (persisted as a standalone per-user folder
  across sessions instead of defaulting to the active document or Folder Sidebar
  root, while presets still retain their own saved writable folder), and added
  pre-run directory validation with red-outline feedback (including optional
  `writable = true` metadata on `dir` fields).
- Show the active file-backed document's directory path (shortened under `~/`
  with a trailing slash) as a compact subtitle beneath its file name in the top
  header bar without increasing the header bar height.
- Bespoke **Based** application icon (`io.github.AverniteDF.Based`).
- **Folder Sidebar** top bar (full-width folder button showing the folder name
  with a trailing `/` and an ellipsis-only full-name tooltip, with clickable path
  breadcrumbs, child subdirectories, path entry with **Browse…** (`Shift+Ctrl+O`),
  and recent folders with per-entry remove buttons, plus collapse button), an
  **Open Folder** dialog with path entry, **Browse…**, and recent folders on
  **Ctrl+B** when no folder is open yet and remembered folders exist on disk,
  a file tree that aligns files without extra expander-arrow indentation and
  auto-refreshes, and bottom status bar with a recursive
  baseline-diff indicator (`△` when no baselines exist, green `▲` when synced,
  or amber `▲ × N` popover) and **Hidden Files** eye toggle.
- Right-click context menu on tab headers (outside the close button)
  offering **Copy file name** and **Copy full path** for saved tabs and **Close
  other saved tabs** when multiple tabs are open, suppressing that tab's
  tooltip while the menu is visible.
- Folder Sidebar multi-selection (clicking an item's leading icon to toggle,
  with a pointer hover cursor and circled-checkmark icons when two or more items
  are selected, plus **Ctrl+Click**, **Shift+Click**, **Ctrl+A**)
  with batch **Open** (for file-only selections, plus single-file **Open**),
  **Cut** / **Copy** / **Paste**, drag-and-drop move/open, **Restore** (in
  Trash), and armed **Delete** / **Delete Permanently**, plus context popovers
  for files, folders, and empty list space (also accessible via the **Menu** key
  or **Shift+F10**, returning focus to the sidebar on dismiss)
  (**Open as Root**, **Find in Folder…**, **New File…**, **New Folder…**,
  **Cut** / **Copy** / **Paste**, **Rename or Move…**, **Copy name/path**,
  **Collapse All**, and a two-click armed **Delete** row), plus sidebar
  keyboard shortcuts (**Ctrl+X** / **Ctrl+C** / **Ctrl+V**, **Esc**, **F2**,
  and **Delete** opening the popover pre-armed), with automatic baseline and
  open-tab synchronization.
- Drag-and-drop moving of files and folders in the Folder Sidebar (with
  auto-expand on hover, baseline relocation, and open-tab synchronization), and
  dropping files onto the tab bar or editor area to open them in a tab.
- **Trash** button and sortable, filterable table popover (**Name**,
  **Location**, **Deleted**, **Actions**) in the Folder Sidebar status bar
  (next to **Hidden Files**) offering **Restore**, two-click armed **Delete
  Permanently**, **Open Trash Folder in Sidebar**, live bottom-row filtering,
  and two-click armed **Empty Trash**, plus **Restore** and armed permanent
  **Delete** in the sidebar context menu when browsing Trash.

### Changed

- **About Based** always shows the standard app description.

- The **Baselines** tab in **Manage App…** now scans the snapshot store and
  ranks link candidates on a background thread, showing a spinner and
  **Scanning baselines…** meanwhile, so a large store no longer freezes the
  dialog. Ranking also shares one time budget per pass.

- **Run Script…** now uses a dialog-level keyboard navigation controller
  matching Manage App: **Ctrl+Tab**/**Ctrl+Shift+Tab** and
  **Ctrl+PageUp**/**Ctrl+PageDown** cycle scripts in the sidebar,
  **Ctrl+Up**/**Ctrl+Down** scroll the active pane vertically from anywhere in
  the dialog, **Up**/**Down** move uniformly across all form fields and footer
  controls with bottom-row fallthrough and top/bottom wraparound, **Left** and
  **Right** wrap across footer controls, `file`/`dir` rows, and `paths` rows
  and action bars, keypad arrow keys are supported, and programmatic focus
  moves always show the focus ring.

- **Manage App…** keyboard navigation now aligns with Run Script and supports
  full cycling: spin controls (**Font size (pt)**, **Spaces per Indent**, and
  **Tab Width**) use **Up**/**Down** for row navigation, **+**/**-** for ±1
  stepping, and digit-only input; **Up**/**Down** fall through across bottom
  footer buttons and wrap via the active tab header; **Left**/**Right** wrap
  across tab headers and multi-control rows; **Ctrl+Tab**/**Ctrl+Shift+Tab**
  (and **Ctrl+PageUp**/**Ctrl+PageDown**) switch tabs from anywhere in the
  dialog; **Ctrl+Up**/**Ctrl+Down** scroll the active page vertically; and
  programmatic focus moves always show the focus ring.

- **Manage App…** now remembers the last selected tab for the rest of the
  session after closing, opening on **Appearance** only on first open.

- Removed `folder-search.py` and `file-stats.py` from the bundled example
  scripts.

- Streamlined the main hamburger menu by removing **New File**, **Open…**,
  **Markdown Preview**, **Close Tab**, and **Quit** (all keyboard shortcuts
  remain active). Changed the primary **Markdown Preview** shortcut to `Alt+V`
  (displayed in the tab header context menu, with `Ctrl+Shift+M` kept as an
  alias), added `Alt+W` as an alias for **Word Wrap** (`Alt+Z`), and added
  `Ctrl+L` as an alias for **Go to Line** (`Ctrl+G`).

- In the Run Script dialog, removed the trash-can button beside the selected
  script’s title, added **Open in editor** to the sidebar row context menu
  to open the script file in a tab behind the dialog, made **Delete script** /
  **Delete script only** and **Delete script and presets** two-click armed
  actions in that menu (removing the confirmation dialog), and made the script
  path below the title clickable to copy the full path to the clipboard (with
  its tooltip removed).

- Replaced the system file and folder chooser dialogs across the app (Open File,
  Save As, Rename or Move, Open Folder, Insert Path / Folder Path / Text from
  File, Find in Files, and Run Script) with a built-in themed `adw::Dialog`
  chooser featuring Back/Forward/Up navigation, clickable breadcrumbs and an
  editable path bar (`Ctrl+L`), live folder filtering (`Ctrl+F`), **Show Hidden
  Files** (`Ctrl+H`), **New Folder** (`Ctrl+Shift+N`), a Places sidebar with
  ChromeOS `/mnt/chromeos` mounts and recent folders, sortable **Name / Size /
  Modified** columns, and persisted sort and hidden-file preferences.

- Markdown Preview horizontal rules, table borders, and table corner radii now
  scale with the content font size (1 px up to 23 pt, 2 px at 24–35 pt, 3 px at
  36–47 pt, and 4 px at 48 pt).

- **Remember open tabs** now also remembers each tab’s **Read Only**, **Word
  Wrap**, and **Markdown Preview** state across sessions.

- **Run Script…** now uses `F9` instead of `F6`.

- **Manage App…** now uses `Ctrl+,` instead of `F4`.

- The tab switcher’s active document row uses a 60%-opaque tint.

- **Manage App…** opens on **Appearance**, which uses **Fonts** and **Themes**
  headings in place of its informational text. **Baselines** has a shorter
  label, and **Behavior** uses the same wide layout as **Appearance**.

- Files, scratchpads, script output, pasted and dropped text, and replacements
  preserve literal tabs. **Edit Indentation** preserves each line’s
  indentation style.

- Right-click the status-bar script gear or spinner to open **Run Script**.
  Missing dependencies now use a thicker red ring.

- Review Changes stores compact undo steps and retains as many as fit in its
  memory budget, replacing the fixed 100-step limit.

- Editor Undo and Redo now use per-tab edit groups and a shared in-memory
  budget. Saving retains history, and replay restores the cursor and selection.

- Run Script warnings show inline filename pills that copy missing dependency
  names and a `chmod +x` pill that makes the script executable.

- The last-edit timer clears after a successful save and returns on the next edit.
- Pinned script rows show green **Running…**, red **cancel**, and undimmed yellow
  **Cancelling…** in the **Run script** popover.

- Successful Save and Save As actions no longer show a **Saved** toast.
- Scratchpad autosave defaults to five seconds, preserving saved preferences.
- Moved **Manage App…** into its own section immediately above **Run Script…**.

- Scratchpads append small edits to a private journal instead of rewriting
  the whole note on every save.

- Scratchpad titles now read **Red Tab**, **Blue Tab**, and so on, with
  a hollow or filled save indicator. **Save a Copy…** suggests
  the matching `.txt` filename.

- Replaced the desktop icon with a bold blue **B**.
- Refreshed the **About Based** title and version layout.

- Renamed the sidebar to **Folder Sidebar**, removed the duplicate main-menu
  Open Folder item, blended its background against the document background, and
  switched its tree to deliberate single-click selection with double-click /
  **Enter** activation and a separate bold indicator for the active tab's file.
- Highlight the active tab with the theme's `based:accent` tint instead of
  tinting the top header bar when a document is dirty.
- Replaced the document status bar's whitespace dot with a solid square (`■`),
  and moved the unsynced-baseline `▲` indicator out of tab titles into the
  document status bar (colored yellow to the left of `■`, clickable to enter
  Diff Mode, shown only when the document differs from its baseline).
- Show a strong-red caret instead of a pilcrow (`¶`) for pure insertions or
  deletions on blank lines in Diff Mode.
- Replaced the **+ Current File** and **+ Current Folder** buttons in the Run
  Script `paths` field widget with an inline **Enter a path** entry (press
  **Enter** to add an existing file or folder, with `~` and relative path
  expansion; trying to add a duplicate flashes the existing row green;
  right-clicking a listed row offers **Copy full path**), unified
  the Open File and Folder Sidebar path-entry placeholders to **Enter a path**,
  and aligned relative path resolution across Open File, Run Script, and Find in
  Files (active tab's folder → open Folder Sidebar root → home).

### Fixed

- Save As and Save a Copy protect destinations that appear or change while
  choosing a path, and report when the destination must be chosen again.
- Trash uses exact Linux filenames and refuses replacement during restore.
  Folder Sidebar warns that moving live items to Trash also deletes their
  baselines, and blocks moves or deletion of scratchpad storage.
- Find in Folder uses the clicked folder, Find in Files distinguishes incomplete
  searches, and match previews and line-number cycling work from the keyboard.
- Run Script reports explicit preset and pin save failures and preserves
  existing state if a size limit or read error prevents saving.

- Editor and Folder Sidebar moves consistently refuse to replace existing
  destinations or reuse paths owned by another tab, including in batch moves.
- The Folder Sidebar compares recursive baseline status in the background so
  reading baselines does not block editing.

- Opening a Trash entry with a malformed `DeletionDate` no longer crashes
  the Trash popover, and entries whose recorded original path is not absolute
  are no longer restorable.

- Manage App no longer scans the snapshot store when it opens on another tab;
  Baselines is scanned the first time it is shown.

- Left/Right in the Manage App footer no longer depends on widget layout
  having settled.

- Fixed **Ctrl+End** followed by clicking a Diff Mode pane jumping back to an
  earlier clicked line (or stopping partway down) when clicked before large-file
  layout validation finishes.

- Fixed large files in Diff Mode ignoring mouse wheel scrolling for a couple of
  seconds on entry while background layout validation completed.

- Fixed keyboard navigation in **Manage App…**: **Down** from the tab header now
  enters the active tab's controls instead of cycling across the tab headers,
  **Up** and **Down** move cleanly row by row across all sections and the footer
  without skipping preference groups or getting trapped in the theme radio
  buttons, and **Tab**/**Shift+Tab** step cleanly through every control.

- Fixed clicking a line in a read-only Diff Mode pane causing its line number
  to turn bold after scrolling.

- Run Script sliders display their current value below the track so changing
  values no longer resizes the track while dragging.

- A changed file timestamp no longer triggers **File changed on disk** when
  the file still contains exactly the last saved text.

- Restored keyboard focus after closing the Folder button's context menu.
- Hide **Close other saved tabs** when no other clean, file-backed tabs can
  be closed, and leave untitled tabs open. Use **Close other saved tabs without
  unconfirmed changes** when an otherwise clean tab is skipped because it has
  unconfirmed accepted changes.
- Clarified the Diff Mode discard prompt when returning to editing.

- Return keyboard focus to the previous work area (active tab editor,
  Find/Replace field, Diff pane, or Folder Sidebar) when closing the **Run
  script** popover, Folder Sidebar **Search** popover, EOL conversion popover,
  or `INS`/`OVR`/`RO` mode popover.
- Clear the sole remaining tab (saved or untitled) in place on close instead of
  replacing it (avoiding tab-bar transition flicker), and keep header chrome
  synchronized.
- Focus the existing `scripts.md` reference tab when clicking the Run Script
  info button again instead of opening a duplicate tab.
- Disabled `adw::TabView`'s `Ctrl+Home`, `Ctrl+End`, `Ctrl+Shift+Home`, and
  `Ctrl+Shift+End` tab shortcuts so those keys move or extend the editor cursor
  to the start and end of the document as expected.
- Preserved relative directory paths between files in different locations in
  the **LLM Prompt Packer** example script (`examples/scripts/prompt-packer.py`)
  instead of collapsing them to bare filenames.
- Avoided creating and immediately closing a temporary tab when opening a file
  fails (preventing document-tab flicker before the **Could not open file**
  dialog appears).
- Preserved Folder Sidebar multi-selection by file path across refreshes (such
  as toggling **Hidden Files**, deleting items, or background directory updates)
  and updated the active selection model before binding new rows so selections
  never shift onto neighboring items.
- Polished Folder Sidebar focus and multi-selection ergonomics: outlined
  checked rows with the theme accent color (`1px` unfocused, `2px` focused),
  tracked range-selection anchors across icon/Ctrl/Shift clicks, made **Space**
  match **Enter** and **Left**/**Right** expand/collapse/navigate folders, kept
  keyboard focus in the sidebar when opening files from it, fixed right-click
  and chevron focus handling, and prevented background auto-refresh polls from
  rebuilding the tree or resetting focus on folder expand/collapse.

[Unreleased]: https://github.com/AverniteDF/based/compare/v1.5.0...HEAD
[1.5.0]: https://github.com/AverniteDF/based/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/AverniteDF/based/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/AverniteDF/based/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/AverniteDF/based/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/AverniteDF/based/compare/v1.0.1...v1.1.0
[1.0.1]: https://github.com/AverniteDF/based/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/AverniteDF/based/releases/tag/v1.0.0
