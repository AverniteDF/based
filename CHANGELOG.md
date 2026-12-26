# Changelog

All notable user-visible changes to **Based** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.9.1] - 2026-12-26

## [1.9.0] - 2026-12-25

### Added

- Added `-w` / `--wait` CLI flag for `based --compare <A> <B>` and positional
  file launches, keeping forwarded single-instance invocations waiting until
  every opened tab closes (or resets in place) without blocking the GUI — for
  `git difftool` / `--dir-diff` and `EDITOR="based --wait"` workflows.
- Added `based --compare <A> <B>` CLI launching for comparing two files or two
  folders from a terminal, script, or `git difftool`, with single-instance
  forwarding, caller working-directory resolution for relative paths (including
  positional arguments and non-UTF-8 filenames), unordered pair deduplication
  across live and dormant restored compare tabs, and stderr validation errors
  with non-zero exit codes without opening a window.
- Folder Compare overview row menus now support selecting all visible rows that
  share a non-unique column value: pointer right-clicking a cell adds a direct
  **Select Group (N)** action for that column, while **Shift+right-clicking** a
  row or pressing **Menu** / **Shift+F10** offers a **Select Group** submenu
  listing every qualifying criterion for that row (including **Extension (N)**
  by case-insensitive file extension, matching modified columns by local
  calendar day, sizes by exact byte count, ignoring missing `—` cells, and
  omitting groups that are already selected).

### Changed

- Restored file/folder comparison tabs, restored Markdown Preview tabs, and
  newly opened comparison tabs now reveal their comparison or preview view
  directly instead of briefly crossfading from an empty editor page.
- Restoring a saved session now keeps inactive tabs (files, scratchpads,
  Markdown previews, and file/folder comparisons) as lightweight shells until
  selected, defers listing a collapsed restored Folder Sidebar until it is
  shown, and builds per-tab editor popup menus on first use to keep startup
  fast with many tabs.
- Startup now loads only the active theme (discovering and loading other
  themes lazily when opening **Manage App… → Appearance** or cycling themes,
  and skipping system style-scheme directory scans for self-contained schemes),
  builds per-tab status-bar popovers lazily on first use, and lists a visible
  restored Folder Sidebar asynchronously in the background so the window paints
  without waiting on large or slow directories.

### Fixed

- Holding **Alt** while switching to another tab with multiple whitespace
  issues now immediately switches the newly active tab's status-bar whitespace
  indicator to its secondary find without having to release and press **Alt**
  again.
- The status bar's **MODE**, **EOL Conversion**, and whitespace-indicator
  popovers now open at their full natural height on first use, resize cleanly
  when rows change while open, and stay anchored to their field labels after
  window or label size changes.
- **Alt+right-click** and **Alt+Menu** now open the active tab's header context
  menu from Folder Compare content surfaces (overview rows, blank/empty list
  area, summary panes, and one-sided review `"No file"` absent panes) while
  keeping toolbars, headers, and path/filter bars excluded, and dismissing
  popovers from the Folder Compare summary view (or a right-only review) now
  restores focus to the active summary or visible diff pane instead of the
  hidden overview list or absent pane.
- Restoring a saved Compare Files or Folder Compare tab no longer rewrites
  recent comparison history, and unavailable or invalid comparison entries now
  count quietly toward the session-restore warning instead of interrupting
  launch with error dialogs.

## [1.8.0] - 2026-12-24

### Added

- Folder Compare overview tabs now support multi-selection (plain,
  **Ctrl**-click, **Shift**-click, **Ctrl+Shift**-click, **Shift+Up/Down**,
  **Space**, **Ctrl+A**, and **Escape**) with independent keyboard focus, a
  `2px` blue inset outline on the focused row, bluish shading on selected rows
  in multi-select (persisting when unfocused), `Tab` / `Shift+Tab` navigation
  out of the list, and sequential batch **Copy** / **Overwrite** actions with
  one aggregate confirmation, **Copying M of N…** progress, collected failure
  reporting, and a single rescan when the batch finishes.
- Folder Compare **Binary differs** rows now open in the read-only two-pane
  summary view (with a `Binary or non-UTF-8 file` note and **Overwrite Left
  Side** / **Overwrite Right Side**), and file-symlink summary cards now show
  the symlink `Target:` line below `Type:`.
- Folder Compare **Type mismatch**, **Too large**, and empty one-sided folder
  rows now open a read-only two-pane summary view displaying icon, entry label,
  size/type/modified/limit metadata, and background-counted folder totals
  (including hidden entries, capped at `50,000+ entries`), with no text editor,
  line numbers, or **Swap Sides**.
- Folder Compare now supports transactional file ↔ folder overwrites (file over
  folder, folder over file, and folder over folder) in addition to file-over-file
  replacement, staging into a unique hidden sibling and moving the existing
  destination to a backup before swapping.
- Folder Compare overview tabs now support **Copy to Right** and **Copy to
  Left** on **Different**, **Binary differs**, and **Too large** file pairs
  (in addition to **Left only** / **Right only** entries), plus keyboard
  shortcuts **Alt+Left** / **Alt+Right** (confirming **Replace existing
  file?** when overwriting) and **Alt+Shift+Left** / **Alt+Shift+Right**
  (overwriting without confirmation). Replacements stream to a temporary file
  and rename atomically.
- Folder Compare overview tabs now use a flat, sortable table as the only view
  (removing the **Tree** toggle and tree-view presentation). The table includes
  a **Location** column (showing `.` for direct children), omits shared
  folders, flattens one-sided folders to their files (keeping empty one-sided
  folders and **Type mismatch** entries as inert rows), shows untruncated text
  in tooltips for ellipsized cells, and saves and restores all four filter
  toggle states plus the sort column and direction per tab when **Remember
  session state** is enabled.
- The **Compare** dialog's path entry context menus now include **Set to
  Current Folder** (in **Folders** mode) or **Set to Current File** (in
  **Files** mode) when an Explorer folder or active file is available.
- Added **Compare…** (`Ctrl+Alt+C`) below **Open Terminal** in the main menu,
  opening a dedicated **Compare** dialog with an explicit **Folders** /
  **Files** switch in the header bar, side-by-side linked path/browse pickers
  (switching between folder and document icons with the mode, outlining invalid
  or duplicate fields in red while unfocused, and pre-filling the left field
  with the open folder or active file when appropriate), a bold **⇄** swap
  button between them, a **Compare** button on the same row, and two recent
  columns (**Folders** on the left, **Files** on the right, up to five rows
  each) with overlaid dismiss buttons (respecting **Remember recent files and
  folders**). Left-clicking a recent row or pressing **Enter** / **Space** opens
  it immediately, while right-clicking or pressing **Alt+Enter** / **Alt+Space**
  fills the fields.
- Right-clicking a single file in the Folder Sidebar (outside Trash) now offers
  **Compare With…** to open two UTF-8 files side by side in a compare tab
  (`⇄ left | right`), reusing Diff Mode review controls with **Swap Sides**,
  in-place atomic right-file writes on **Confirm** (with open-tab conflict and
  external-change checks), and **F5** refresh. Comparing two identical files
  opens the comparison tab and shows a neutral **Files are identical** toast;
  confirming all changes shows the same toast and stays in Diff Mode, and
  **Esc** / **Close** closes the tab.
- Right-clicking the Folder Sidebar root button or a single folder row (outside
  Trash) now offers **Compare With…** to open a Folder Compare tab with a
  cancellable background scan, merged tree with roll-up statuses, **Identical** /
  **Left only** / **Right only** / **Hidden** filters, **Swap Sides**, **Open
  Left** / **Open Right**, **F5** refresh, and drill-in pair review that
  refreshes the row and advances to the next difference on return.
- Open Compare Files and Folder Compare tabs are now saved and restored across
  launches when **Remember session state** is enabled, and Folder Compare
  highlights **Refresh** in blue when either folder changes on disk.

### Changed

- Folder Compare overview summary counts (and **Folders are identical**) are
  now rendered as compact outlined pills instead of dot-separated text.
- Two-pane comparison headers (Diff Mode and the Folder Compare summary view)
  now show the full path as a tooltip whenever the displayed header path is
  shortened (for example, with `~`) or ellipsized, and each header has a thin
  grey bottom border matching the divider between the panes.
- The Diff Mode and Folder Compare summary toolbars now span the full width
  of their view without outer margins, while keeping their internal button
  padding.
- The Diff Mode panes, main editor, Markdown Preview, process log view, Folder
  Compare overview list, and Folder Sidebar tree no longer paint Adwaita's
  scroll-edge shadow gradients on any edge.
- Folder Compare one-sided views and summary views now replace **Swap Sides**
  and staged **Delete File** / **Confirm** actions with explicit left/right
  side-action buttons (**Delete File** / **Delete Folder**, **Copy to Right** /
  **Copy to Left**, and **Overwrite Left Side** / **Overwrite Right Side**).
  Deleting asks for confirmation and moves the entry to Trash; destructive
  overwrites in both row views and context menus are labeled **Overwrite Right
  Side** / **Overwrite Left Side** and prompt **Overwrite existing file?** /
  **Overwrite existing folder?**. **Swap Sides** remains in the Folder Compare
  overview and normal text-diff reviews.
- Folder Compare copy and replace operations now run in the background (ignoring
  duplicate requests for an in-flight path), and scan/copy progress (spinner,
  **Scanning…** / **Copying…** text, and a red cancel icon button to the left
  of the spinner for scans) now replaces the summary counts inline in the filter
  bar after a brief delay (`150 ms`) so rows never shift or flicker.
- Folder Compare column headers no longer paint hover or pressed background
  shading (keeping the keyboard focus outline) and now use the pointer cursor.
- Folder Compare overview tabs now replace the inline filter buttons and
  hidden toggle with an eye icon menu button opening a popover with
  **Identical**, **Different**, **Left Only**, **Right Only**, **Issues**
  (covering **Type mismatch**, **Binary differs**, **Too large**, and
  **Unreadable**), and **Hidden** checkmark toggle rows with left-aligned
  checkmarks, tint the eye button yellow while any status filter is off, show
  **No matching items** (with a **Reset filters** button) / **Folders are
  empty** when the table has no rows, add a linked **Copy to Left** / **Copy to
  Right** split
  button beside it (each side independently disabled when the list is unfocused
  or not actionable for the selected row), rename **Type differs** to **Type
  mismatch**, spell out `N left only` / `N right only` / `N type mismatch` /
  `N too large` in summaries, and color error summary counts red to match their
  status symbols.
- Folder Compare overview row context menus can now be opened with **Menu** /
  **Shift+F10**, display `Enter` instead of `Return`, show keyboard shortcuts,
  replace **Open Left** / **Open Right** with **Open** (`Enter`, for **Left
  only** / **Right only** files) or **Compare** (`Enter`, for **Different**
  files), and change **Refresh** (`Alt+F5`) to refresh that single row while
  **F5** continues to rescan both folders.
- Folder Compare **Status** column now uses compact color-coded symbols (`✔︎`
  green for **Identical**, `▲` yellow for **Different**, `◧` / `◨` grey for **Left only** / **Right only**, `▲`
  red for **Type mismatch** / **Binary differs**, and `⚠︎` red for **Too large** /
  **Unreadable**) with full status labels in hover tooltips, shrinking
  the column from `112 px` to `64 px`.
- Folder Compare now flags differing file pairs over 16 MiB as **Too large**
  immediately during the scan (leaving identical pairs over 16 MiB as
  **Identical**).
- Folder Compare overview summaries now highlight `N different` in yellow
  (`.warning`, matching the **Status** column) and **Folders are identical** in
  green (`.success`).
- Folder Compare **Left modified** and **Right modified** columns now show
  the local date and time (`YYYY-MM-DD HH:MM`) in a tooltip on hover while
  keeping the compact `YYYY-MM-DD` display, and temporarily show `HH:MM:SS`
  while **Alt** is held.
- Removed **Compare With…** from Folder Sidebar context menus in favor of the
  dedicated **Compare…** dialog (`Ctrl+Alt+C`), which now pre-populates from
  the focused non-Trash sidebar item (or root folder button), fills both sides
  when two items of the same kind are checked in checkmark mode, and focuses
  the right field when the left is pre-populated (or **Compare** when both are
  valid).
- The **Compare** dialog now defaults to **Folders** mode when the window
  first starts (instead of **Files**).
- The duplicate-name prompt when installing a script in **Run Script** is now
  titled **Choose a Different File Name** to match other input-prompt dialogs.
- Standardized confirmation dialog question headings to sentence case
  (**Reload from disk?**, **Replace existing file?**, **Overwrite preset?**,
  **Delete baseline?** / **Delete baselines?**) and capitalized the
  **Reinstall Script** confirmation button to match other dialog buttons.
- Tab headers now show `⇄` on any tab actively reviewing a diff (baseline Diff
  Mode, file compare, or a Folder Compare tab drilled into a file pair),
  overridden by `▲` when accepted review changes are awaiting **Confirm**. File
  and folder compare tabs show symbolic file/folder icons, mirrored in the
  header bar, and Folder Compare overview tabs omit `⇄`. The header bar and
  window title also mirror `⇄` / `▲` for document tabs.
- Removed the **Updated right file** toast on partial Compare Files confirms
  and Folder Compare confirms to match Baseline Diff Mode (**Files are
  identical** is still shown as a success toast when confirming changes makes
  both files match, and neutral on initial open).
- In Diff Mode and Compare Files tabs, **Close** now uses blue suggested-action
  styling when the two panes are identical.
- **Copy Selected Text** now selects all and copies the focused pane when no
  text is selected in Diff Mode, Compare review, or hunk inspection, matching
  editor behavior (an empty buffer still shows **No selected text to copy!**).
- In full Diff Mode and Compare review, changing the focused hunk now clears
  any existing text selection in both panes to avoid stale copies.
- In the Folder Sidebar, **Ctrl+X** and **Ctrl+C** now briefly clear the
  targeted rows' selection shading (100 ms) to visually acknowledge the action
  while keeping Cut rows dimmed.
- Folder Compare overview tabs now right-align **Left size**, **Left
  modified**, **Right size**, and **Right modified** (headers and cells) with
  tabular numerals.
- In Folder Compare overview tabs, pressing **Space** or single-clicking a
  folder's `▸`/`▾` disclosure indicator now expands or collapses that folder
  (with a slightly wider 18 px hit target and selection kept on the folder).
- In Folder Compare overview tabs, pressing **Left** on a file row or an
  already-collapsed subfolder now moves selection and focus to its parent
  folder.
- In the Folder Sidebar, folder row context menus now place **New File…** and
  **New Folder…** in their own section with a separator above **New File…**.

### Fixed

- Folder Compare and File Explorer rows that keep selection while focus is
  outside the list now still show hover highlighting when the pointer moves
  over them.
- Folder Compare Flat view now includes **Type mismatch** entries where one side
  is a folder and the other is a file (previously hidden because empty
  directory-like nodes were only kept for **Left only** and **Right only**).
- Recent comparison rows in the **Compare** dialog now keep hover highlighting
  when hovering over the overlaid dismiss button, matching other recent entry
  lists in the app.
- The **Compare** dialog now caps recent comparisons at five per kind
  (**Folders** and **Files**) instead of ten combined, so comparing many files
  no longer evicts remembered folders (and vice versa).
- Keyboard navigation in the **Compare** dialog now moves cleanly with arrow
  keys across the header mode toggle, picker row (stepping out of text entries
  at start/end with no selection), and both recent comparison columns
  (**Left**/**Right** between **Folders** and **Files**, **Up** from the top
  row back to the picker row), lets **Delete** remove a focused recent row, and
  restores focus after removing a row by keyboard.
- File comparison tabs (Compare Files and Folder Compare file-pair reviews) now
  check both compared files for external changes on window focus and tab
  selection, prompting **Reload from Disk** / **Keep Current Text** for
  modifications, **Discard** / **Keep Current Text** (**Discard it or keep
  version in memory?**) when one side is removed (switching it to **No file**),
  and **Close Review** / **Close Tab** when both are gone, while keeping a
  warning toast for other read errors.
- Confirming a staged **Delete File** after the right file changed on disk now
  labels the destructive prompt button **Move to Trash** instead of
  **Overwrite**, and both Folder Compare confirm and external-change callbacks
  now match the active file pair rather than the root folders.
- Expanding a **Left only** or **Right only** folder in a Folder Compare tab
  now shows its contained files and subfolders (and detects changes inside them
  for the **Refresh** indicator).
- In Folder Compare tabs, activating a **Left only** or **Right only** file
  now opens it in Diff Mode without hunk highlighting, displaying **No file** on
  the absent pane and replacing the five hunk buttons with **Copy to Right**
  (for **Left only**) or **Delete File** (for **Right only**, switching the
  right pane to **No file** until **Undo** or moving to Trash on **Confirm**,
  with **Right** / **Left** as shortcuts). Right-clicking a **Left only** or **Right only** file or folder
  now offers **Copy to Right** or **Copy to Left** (including for binary,
  oversized, or non-UTF-8 files).
- Switching back to a Folder Compare or Compare Files tab now restores keyboard
  focus to its tree (on the previously selected row) or review pane instead of
  the hidden editor view.
- Folder Compare overview rows now hide selection shading while keyboard focus
  is outside the tree (matching the Folder Sidebar) and keep hover shading
  separate.
- Clicking a partially offscreen tab header now activates that tab on the
  first click instead of only scrolling it into view.
- Fixed a crash when running **Compare With…** on a file or folder pair that
  is already open in an inactive tab.
- **Copy Selected Text** now targets the active compare pane during **Compare
  Files** and **Folder Compare** review instead of the hidden editor buffer.
- Fixed a crash (`RefCell` borrow conflict) when pressing **Left** to
  collapse an expanded folder row in the Folder Compare overview.
- Expanding, collapsing, filtering, or refreshing in the Folder Compare
  overview now preserves the selected row and keeps keyboard focus on it
  instead of jumping to the first row.

## [1.7.1] - 2026-12-21

### Changed

- In the Folder Sidebar, **Right** on an expanded folder now moves to its first
  item, and on a file moves to the next sibling within the same parent folder
  when one exists, stopping at the folder boundary.
- Recent folders now record only explicit folder opens; tree navigation and
  choices from the folder popover no longer add entries.
- Choosing a folder from the folder popover while a sidebar row had focus
  selects and focuses the first row in the target folder. Moving up when the
  folder just left is not listed (for example when hidden) now selects the
  first row instead of leaving focus without a visible row.
- In the Folder Sidebar, **Left** and **Backspace** on a focused row now
  collapse an expanded folder, select its parent row, or move the sidebar root
  up one level and select the folder just left when already at the top of the
  listing.
- Moving the sidebar to its parent with the Up button or **Ctrl+Alt+Up** now
  selects and focuses the folder just left when a sidebar row had focus,
  while leaving focus unchanged from the editor or Up button.
- Opening a folder as the sidebar root by double-clicking it or pressing
  **Enter** now selects its first item so the focused position is visible.
- **Open folder in sidebar** now selects and focuses the tab's file row
  without switching tabs, falling back to the file tree when the row is not
  shown.

### Fixed

- **Left** and **Backspace** now leave an empty Folder Sidebar root for its
  parent and select the folder just left, and parent navigation from a focused
  tree restores that selection even when the current listing has no rows.
- Tab and Shift+Tab in the Folder Sidebar now leave the file tree through the
  normal focus order instead of moving keyboard focus invisibly among rows,
  and row shading is hidden while focus is outside the tree and restored when
  focus returns.

## [1.7.0] - 2026-12-21

### Changed

- The **Alt**-revealed Back/Forward buttons and the **F12** **Spelling**
  popover now share the same top-right corner in the editor, the active
  tab's vertical scrollbar stays thin while either is showing, and both move
  below the Find/Replace bar while it is open.

### Fixed

- Streaming script runs now buffer pending output through a bounded,
  head-trimming 16 MiB queue (instead of an unbounded channel) and yield
  between pipe read turns so **Stop**, **Rerun**, and close remain responsive
  even under continuous `stdout`/`stderr` output.
- Batch **Create Baselines…** now writes baselines atomically without
  overwriting existing ones (skipping any created concurrently), and
  `move_baseline` rejects symlinked sources inside the baseline store.
- **Trash** restore now supports directories and symlinks across filesystems
  (falling back to copy-and-remove on `EXDEV`).
- Folder Sidebar copying now cleans up partial destination directories on
  error and retargets relative symlinks that would otherwise point outside the
  copied tree (while keeping internal relative links inside a copied folder).
- Spelling suggestion selection now trims surrounding punctuation so
  accepting a suggestion preserves adjacent commas, quotes, or parentheses.
- Dismissing the **Spelling** popover opened with **F12** / **Shift+F12** now
  returns keyboard focus to the text-editing area (or the previously focused
  work area).
- Choosing a suggestion from the **F12** / **Shift+F12** **Spelling** popover
  now still replaces the word shown there and records one undo step even when
  moving focus into the popover drops the editor selection, keeping earlier
  undo history intact.
- **Undo** and **Redo** now stay enabled after cursor or selection moves such
  as mouse clicks and **F12** / **Shift+F12** spelling navigation, so the first
  **Ctrl+Z** or context-menu **Undo** after such a move undoes the preceding
  edit instead of being ignored until a second attempt.

## [1.6.1] - 2026-12-20

### Fixed

- **F12** / **Shift+F12** spelling navigation now advances from the word shown
  in the open **Spelling** popover even if the editor selection is lost while
  the popover has focus.

## [1.6.0] - 2026-12-20

### Added

- **Format → Sort** (**Alt+S**) adds line sorting, reversing, and
  deduplication to editable editor tabs with at least two lines, operating on
  the lines touched by the selection or the whole document as a single undo
  step while preserving slot line endings. **Ascending** and **Descending**
  submenus each offer **Case-Insensitive** (with exact-text tie-break),
  **Case-Sensitive**, and **Natural**; below a separator are **Reverse Order**
  and **Remove Duplicates** (keeping the first occurrence and reporting the
  removed count). No-op runs show an informational toast.

- **Manage App… → Behavior** now has a **Spell Check Language** setting, off
  by default, listing installed system spell-check dictionaries. When a
  language is selected, right-clicking a selected word in an editable editor
  tab offers a final **Spelling** section with up to ten suggestions; choosing
  one replaces the word (keeping surrounding whitespace), places the cursor
  after it, and is one undo step. There are no underlines or background checks,
  and read-only tabs and Markdown Preview do not offer it. The language picker
  lists long dictionary names in full in a fixed-size-while-open popover, has a
  plain **Filter** field (with a top-aligned **No matching languages** empty
  state, **Up**/**Down** navigation, and **Esc** clear-then-close), and shows
  the chosen name as a tooltip when it is ellipsized in the Behavior row.
- **F12** and **Shift+F12** now select the next and previous unrecognized word
  in editable editor tabs when **Spell Check Language** is enabled, wrapping
  around silently (or opening for the currently selected unrecognized word or
  term first if the **Spelling** menu is hidden), opening/reusing the
  **Spelling** menu in the top-right
  corner (showing the current word dimmed at the top with a **+** button beside
  it to add the word to your personal dictionary and advance, followed by
  suggestions if any), and skipping URLs, paths, emails, tokens with digits or
  underscores, and mixed-case identifiers. Pressing **F12** or **Shift+F12**
  in an editable editor tab while **Spell Check Language** is **Off** shows a
  **Spell Check Language is Off** warning toast; they are no-ops in read-only
  tabs, Diff Mode, Markdown Preview or process output.
  Adding a word with **+** shows a confirmation toast, **Manage App… →
  Behavior → Personal Dictionary** provides an **Edit** button (enabled when a
  language is selected) that opens Enchant's `.dic` file in a tab and reloads
  the dictionary on save, and **Ctrl+F12** opens the personal dictionary
  directly (showing a **Spell Check Language is Off** warning toast when
  spelling is **Off**).
- **Alt+Space** and **Alt+Shift+Space** add or remove one leading ASCII space
  on a multi-line selection while skipping truly empty lines (unindented
  non-empty lines still block **Alt+Shift+Space**, and tab/mixed-indent rules
  still apply; some desktop environments capture **Alt+Space** for the window
  menu).

### Changed

- With **Auto Indentation** enabled, pressing **Backspace** immediately after
  **Enter** (before any other input, selection, or cursor move) now erases all
  of the auto-inserted indentation in one undo step, and pressing **Enter**
  again immediately leaves the blank line empty while keeping the new line
  indented.

## [1.5.0] - 2026-12-19

### Changed

- **Remember session state** in **Manage App… → Behavior** is now on by
  default.

### Fixed

- Saving now checks the full file identity (`device`, `inode`, size, `mtime`
  and `ctime`) before replacing a live file, catching timestamp-preserving
  edits and concurrent changes made between the check and the write.
- A complete-length scratchpad journal record that fails its SHA-256 checksum
  is now treated as corruption and preserved instead of being silently
  discarded; truncated final records still recover automatically.
- Trusted unsandboxed script presets now re-check their content hash
  immediately before launch.
- Context menus with section separators now size to show all action rows
  without vertical scrolling, including the tab header context menu when the
  tab bar is not overflowing.

## [1.4.0] - 2026-12-19

### Added

- **Manage App… → Behavior** now has a **Remember recent files and folders**
  switch, on by default. Turning it off immediately clears the stored recent
  lists, hides them in menus and dialogs, and stops recording new recent files
  or folders; turning it back on starts from an empty history. Failure to remove
  the stored lists is reported with a warning toast.
- In the editor, **Ctrl+Space** and **Ctrl+Shift+Space** now select the next or
  previous occurrence of the whitespace issue currently advertised by the
  status-bar indicator, wrapping at either end; holding Alt targets the
  indicator's secondary find, and a clean document consumes the keys without
  changing the text.
- The Folder Sidebar top bar now has an Up button, and **Ctrl+Alt+Up** moves
  the sidebar to the parent folder whenever the sidebar is open without moving
  keyboard focus away from the editor; both are disabled at the filesystem root
  and at the Trash root.

### Changed

- The Folder Sidebar top bar no longer has the collapse (`<`) button.
- In an editable editor tab, **Alt+Backspace** now directly trims trailing
  whitespace from the lines touched by the selection (or the whole document)
  instead of opening the Trim Whitespace menu; **Alt+Del** still opens that
  menu.
- The Folder Sidebar **Folder** popover no longer shows a row of child
  subdirectories, leaving just the path breadcrumbs, path entry with
  **Browse…**, and recent folders.
- In the Folder Sidebar, double-clicking a folder or pressing **Enter** on it
  now makes that folder the sidebar root instead of expanding it; **Space**
  expands/collapses a folder, and files still open with double-click, **Enter**,
  or **Space**.
- The Folder Sidebar folder context menu no longer offers **Open as Root**.
- **Manage App… → Behavior** now combines **Remember open tabs** and
  **Remember sidebar state** into a single **Remember session state** switch
  (off by default).

### Fixed

- The filesystem root (`/`) is no longer remembered or listed as a recent
  folder; it remains available as **Filesystem** in the Open File chooser.

## [1.3.0] - 2026-12-18

### Added

- **Manage App… → Appearance** now has a linked **...** segment attached to the
  right of the **Font family** field, like a split control. It opens a
  searchable popover of installed font families. Each row keeps the family name
  in the interface font and previews `The quick brown fox jumps over the lazy
  dog` beneath it in that family at 12 pt, so symbol fonts cannot obscure their
  names.
  Choosing a family moves it to the front of the **Font family** fallback list
  without duplicating it or disturbing the other entries; it remains a draft
  until **Apply** or Enter and never changes the font size.
- **Manage App… → Baselines** now includes a row beneath the **Orphaned
  baselines** heading with **Select All** / **Deselect All** (plus **Ctrl+A** /
  **Ctrl+Shift+A**) and a split-control-like group with **Folder** on the left
  and a **Filter orphan paths** text field attached on the right that narrows
  the list live by case-insensitive path substring. Selecting a folder
  relabels **Folder** with its virtual path, using middle ellipsis up to 40
  characters and showing the full path as a tooltip only while ellipsized.
  Accepting the **Filter by Folder** dialog moves keyboard focus to the filter
  field. **Ctrl+A** / **Ctrl+Shift+A** operate only while focus is within the
  orphan cleanup region.
  When the filters match no orphans, a placeholder says **No orphaned baselines
  match the current filters.** and **Select All** is disabled.
  **Folder**
  opens a **Filter by Folder** dialog over the compacted virtual folder
  hierarchy of orphaned baseline paths, and **Delete Selected** counts and
  deletes only checked rows that are currently listed.

### Changed

- The **Current document** row in **Manage App… → Baselines** now explains a
  document that already has a baseline with just `This document already has a
  baseline.` instead of also mentioning linking.
- The **Orphaned baselines** heading now shows `Renaming or moving files outside
  of Based may create orphans` as right-aligned caption text instead of an info
  icon with a tooltip.
- **Manage App… → Appearance** now places **Apply** (formerly **Apply Font**)
  compactly in the **Fonts** section header and hides it while the font fields
  already match the current settings, keeping the **Editor** section directly
  beneath **Fonts**.
- The **Font family** text field no longer has a tooltip.
- The default font family is now `JetBrains Mono, Monospace`, matching the
  generic family name shown in the font chooser.

### Fixed

- The Folder Sidebar **Folder** popover now sizes to its contents instead of
  reserving a blank row beneath short subdirectory lists and limiting recent
  folders to a small capped scroll area; its subdirectories occupy one
  sideways-scrolling row without a visible scrollbar, with edge fades where
  more entries lie off-screen and **Home**/**End** jumping to the left-most/
  right-most subdirectory when one is focused (unless already there).

## [1.2.0] - 2026-12-17

### Added

- The Folder Sidebar context menu can now create baselines in bulk via
  **Create Baselines…** for folders or multi-selections, opening a modal dialog
  listing every qualifying file (recursively) with per-file and per-folder
  checkboxes.

### Changed

- The **Create Baselines** dialog's confirm button now reads
  **Create Baselines (N)** (or **Create Baseline (1)** for a single file)
  instead of **Create N Baselines**.
- The **Create Baselines** dialog's footer now shows files that already have
  baselines as a stacked-documents icon plus `× N` (with the full
  `N files already have baselines` sentence as a tooltip) instead of spelling
  the count out in the footer.
- Read-only documents now show a padlock icon in front of their name in
  their tab and in the header bar instead of a `(Read-Only)` suffix (the
  window title seen outside the app keeps the textual suffix); script
  output tabs keep their play, log, and gear icons, which take precedence
  over the padlock. Scratchpads keep their colour swatch in the tab but
  show the padlock in the header bar when read-only.
- Holding `Alt` no longer auto-opens the Find Whitespace popover; it now
  always swaps the status-bar whitespace dot to the next-highest-priority
  issue type whenever 2+ issue types exist, while right-clicking the dot
  opens the non-focusable popover.
- The Folder Sidebar **Trash** popover now keeps its height and bottom bar
  in place while filtering or sorting, like **Search**, instead of shrinking
  and floating its bottom bar up as the visible items change.

### Fixed

- The **Font family** text field in **Manage App… → Appearance** now stays at
  its natural height and is vertically centred in its row instead of
  stretching to the full row height.
- Scrollable popovers (Folder Sidebar Search, Trash, Unsynced Baselines,
  Folder, and item context menus; status-bar **Run Script**; tab overflow
  switcher; and **Run Script** dialog popovers) now cap their height to
  two-thirds of the display height and scroll instead of using fixed pixel caps
  or overflowing short displays.
- Pressing `Menu`, `Alt+Menu`, or `Shift+F10` while focus is inside any open
  popover (including popovers with an auto-focused text entry such as Open
  File, Folder, and Run Script) now closes the popover instead of opening
  GTK's default text-entry context menu on top of it.
- Opening a new tab in an overflowing tab bar (for example pressing `F1` to
  open the User Guide while scrolled to the left) now autoscrolls far enough
  to reveal the entire new tab header instead of stopping partway while the
  tab is still expanding.
- The status-bar **Run Script** popover no longer leaves extra whitespace
  beneath the remaining script row or **No matching scripts** message when
  filtered to one or zero items.
- The status-bar **Run Script** popover no longer shrinks slightly and gains
  a scrollbar on the first filter keystroke; its height and scroll state are
  now correct when opened.

## [1.1.0] - 2026-12-16

### Added

- Unified streaming **Run Script** execution with three `output` modes —
  `mixed` (default), `stdout`, and `stderr` — plus `output_field` (per-run /
  per-preset output mode selection via a `choice` field) and `monospace = true`
  (`text`/`multiline` fields):
  - `output = mixed` (default) streams merged `stdout` and bold `stderr` live
    into a strictly read-only process output tab (with ANSI stripping,
    UTF-8/NUL sanitization, smart tail-following auto-scroll, 16 MiB
    head-trimming, dimmed trailing `--- Exited (N) ---` / `--- Stopped ---`
    status line, inline **Rerun** / **Stop** symbolic icon controls in the
    status bar, read-only context menu with **Clear** (`Ctrl+Del`) while
    running,
    tab reuse for named presets, status-bar stop support, **Save As** disabled
    while running and pre-filled with a start-time timestamped filename
    (`<stem>-YYYY-MM-DD-HHMMSS.<ext>`) that turns the tab into an editable file
    on disk, and **Markdown Preview** once finished).
  - `output = stdout` streams `stdout` live into a strictly read-only process
    output tab (omitting `--- Exited (0) ---` so the tab stays pure `stdout`)
    while streaming `stderr` behind an inline **Log** symbolic icon toggle
    button in the tab's status bar (with a read-only context menu offering
    **Clear** via `Ctrl+Del` while running; `[log]`-prefixed lines appear neutrally
    without a toast;
    unflagged lines tint **Log** yellow and non-zero exits tint **Log** red,
    showing a brief exit-status popover above **Log** on the active tab,
    auto-opening **Log** when `stdout` is empty, and showing **Show Log**
    toasts only for background tabs; **Save As** and **Markdown Preview** are
    disabled while **Log** view is active).
  - `output = stderr` runs quietly in the background, discarding `stdout` and
    buffering unflagged `stderr` silently (up to 16 MiB with head-trimming)
    before surfacing it via a **Show Output** toast and a transient **View
    stderr** row in the status-bar **Run Script** popover (tinting the gear
    icon/spinner yellow until opened or dismissed), completing silently on a
    clean exit with no unflagged `stderr`.
  - Graceful `SIGTERM` cancellation (500 ms before `SIGKILL`) for all scripts,
    and an updated bundled `shell-command.sh` (renamed from `run-command.sh`)
    with a monospace command box, optional working directory, and **Mixed** /
    **Stdout** / **Stderr** output selection.
- Added **`Alt+O`** to toggle the **Open File** popover (updating the header
  button tooltip to `Open File (Alt+O)`), **`Alt+B`** to toggle the File
  Explorer's **Folder** popover (revealing the sidebar first when a folder is
  already set, or opening the **Open Folder** dialog/chooser when none is set),
  and **`Ctrl+Alt+B`** to open the **Open Folder** dialog directly at any time
  (filtering out the currently open root folder from its recent list).

### Changed

- Unified **Run Script** onto the single streaming runner with `output = mixed`
  (default), `stdout`, and `stderr` (removing the separate buffered batch
  runner and the **Commands** tab in favor of **Run Script** +
  `shell-command.sh`), and updated the bundled `prompt-packer.py`,
  `coding-project-report.py`, and `create-archive.sh` to use `output = stdout`
  and stay silent on `stderr` during clean runs under Based.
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
- Idle process tabs now display a monochrome gear prefix (`⚙︎`) in the tab bar
  when not running (switching to `▶` while running).
- Scripts with invalid metadata headers in the **Run Script** sidebar now show
  a yellow warning icon with a **Header error** tooltip beside their filename
  instead of appending `(header error)` to the filename.
- Recent-item hide buttons in the **Open File** popover, the File Explorer's
  folder popover, and the **Open Folder** (`Ctrl+B`) recent-folders dialog now
  use the same circular overlaid `×` button style as the **Run Script**
  popover's `stderr` rows.
- Improved keyboard navigation in the **Open File** popover, the File
  Explorer's folder popover, and the **Open Folder** (`Ctrl+B`) recent-folders
  dialog (`Up`/`Down` wrapping across rows, `Left`/`Right` stepping within rows
  including `entry ↔ Browse…` and `row ↔ hide button`, `Home`/`End` outside
  text entries, and `Delete` to hide a focused recent entry).
- Choosing the already-active tab in the tab header context menu's overflow tab
  switcher now scrolls the tab bar to reveal its header when scrolled
  off-screen.
- Right-clicking the document title in the header bar now opens the active
  tab's full tab header context menu (**Copy file name**, **Copy full path**,
  **Close other saved tabs**, **Open folder in sidebar**, and the overflow tab
  switcher when applicable) instead of only the two copy actions.

### Fixed

- The **Run Script** dialog's header **Install** button now appears when no
  scripts are found and bundled scripts are missing (for example, on a fresh or
  empty `~/.local/share/based` directory).
- On startup, the tab bar now automatically scrolls after initial layout so the
  active tab header is visible when many tabs are restored or opened from the
  command line.
- New script output tabs now sort alphabetically by their display name (when
  alphabetical tab sorting is enabled) and are inserted, titled, and selected
  without mid-setup reordering so the tab bar scrolls smoothly to them without
  jostling.
- The tab header context menu's overflow tab list now updates tab titles live
  while open (for example, changing a process tab's `▶` icon to `⚙︎` when a
  running script finishes).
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

[Unreleased]: https://github.com/AverniteDF/based/compare/v1.9.1...HEAD
[1.9.1]: https://github.com/AverniteDF/based/releases/tag/v1.9.1
[1.9.0]: https://github.com/AverniteDF/based/releases/tag/v1.9.0
[1.8.0]: https://github.com/AverniteDF/based/releases/tag/v1.8.0
[1.7.1]: https://github.com/AverniteDF/based/releases/tag/v1.7.1
[1.7.0]: https://github.com/AverniteDF/based/releases/tag/v1.7.0
[1.6.1]: https://github.com/AverniteDF/based/releases/tag/v1.6.1
[1.6.0]: https://github.com/AverniteDF/based/releases/tag/v1.6.0
[1.5.0]: https://github.com/AverniteDF/based/releases/tag/v1.5.0
[1.4.0]: https://github.com/AverniteDF/based/releases/tag/v1.4.0
[1.3.0]: https://github.com/AverniteDF/based/releases/tag/v1.3.0
[1.2.0]: https://github.com/AverniteDF/based/releases/tag/v1.2.0
[1.1.0]: https://github.com/AverniteDF/based/releases/tag/v1.1.0
[1.0.0]: https://github.com/AverniteDF/based/releases/tag/v1.0.0
