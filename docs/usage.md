# Using Based

Look for the bold blue **B** on a charcoal disc in your desktop's app launcher.
On ChromeOS, if the launcher still shows an older icon after an update, remove
the Based desktop entry from `~/.local/share/applications/`, wait until Based
disappears from the launcher, and run `./install.sh` again from a checkout.

## Tabs and Folder Sidebar

- **Single-window tabbed editing:** Based runs as a single window with a tab
  bar (`adw::TabBar` + `adw::TabView`). **Ctrl+N** opens a new empty untitled
  tab; **Ctrl+O** (or the header Open menu) opens a file in a new tab, reusing
  the active tab if it is untouched, empty and untitled. Both remain enabled
  even while the active tab is in Diff Mode.
- **Tab navigation and closing:** Switch tabs with the tab bar,
  **Ctrl+Tab** / **Ctrl+Page_Down** (next tab), or
  **Ctrl+Shift+Tab** / **Ctrl+Page_Up** (previous tab). Retrace visited tabs
  with **Alt+PgUp** (Go Back) and **Alt+PgDn** (Go Forward), mouse Back/Forward
  side buttons, or the Back/Forward icon buttons that appear in the top-right
  corner of the active tab's editing area while an **Alt** key is held (only
  while at least one direction is available). Their top-right corner aligns
  with the **F12** **Spelling** popover, the active view's vertical scrollbar
  stays thin while either is showing, and both move below the Find/Replace bar
  while it is open. While those buttons are shown,
   type **<** to go back or **>** to go forward without releasing Alt
   (**Alt+Shift+,** / **Alt+Shift+.** on a US keyboard). Tab-visit history is
  bounded and session-only, includes saved files, untitled tabs, and
  scratchpads, and preserves each tab's latest caret and scroll position.
  Ordinary tab switches (including opening a tab or jumping to a search match
  in another tab) add a visit and clear any forward branch after going Back;
  moving within a tab does not. Closed tabs and tabs in Diff Mode are skipped,
  and history navigation is unavailable while the active tab is in Diff Mode.
  The active tab is
  highlighted with the theme's `based:accent` tint. A `●` prefix marks unsaved
  document text, `⇄` marks a tab actively reviewing a diff (baseline Diff Mode,
  file compare, or a Folder Compare tab drilled into a file pair), and `▲`
  marks accepted review changes awaiting **Confirm** (overriding `⇄`). If both
  `▲` and `●` apply, the tab shows `▲ ●` before its name; if `⇄` and `●` apply,
  it shows `⇄ ●`. Saving the document clears the dot but leaves the triangle.
  Compare tabs also show a file icon (file comparison) or folder icon (folder
  comparison), mirrored in the header bar; Folder Compare overview tabs show
  only the folder icon with no `⇄` prefix. The header bar and window title
  mirror the active tab's `⇄` / `▲` prefix. Process tabs show a symbolic play
  icon while running, a log icon when viewing the log of a stopped run, and a
  gear icon when idle.
  Hovering a saved tab shows its full path; right-clicking anywhere in
  a tab header except its close button, right-clicking the document title in
  the header bar, or **Alt+right-clicking** or pressing
  **Alt+Menu** in the active tab's content area (editor, Markdown Preview,
  Diff Mode / Compare review panes including absent panes, or Folder Compare
  list/empty state and summary panes — anchored at the pointer, caret, focused
  row, or content top-left) opens a menu with **Copy file
  name** and **Copy full path** (for saved tabs, flashing the header copy
  button's checkmark with no toast), then **Close other saved tabs** (shown
  only if another file-backed tab has no unsaved edits or uncommitted review
  changes). It closes all such tabs and leaves untitled tabs open.
  The label becomes **Close other saved tabs without unconfirmed changes** if
  another saved tab stays open solely because it has unconfirmed accepted
  changes.
  **Open folder in sidebar** shows the clicked tab's containing folder without switching
  tabs, then selects and focuses the tab's file row. If that row is absent
  (for example because the file is hidden or was deleted), focus moves to the
  file tree without clearing its current selection. It is omitted when the
  sidebar is already visible at that exact folder. When the tab bar requires
  scrolling, the menu lists all regular tabs below these actions, sorted
  alphabetically ignoring change markers and
  letter case. Single-line titles are vertically centered. Same-named files
  show their folders on a smaller, dimmer second line. Open scratchpads share a
  full-width swatch row below a divider.
  The theme-accent highlight is 60% opaque on a tab row and fully opaque on
  a scratchpad swatch. Choose a row or swatch to switch to that tab (or, if it
  is already active and scrolled off-screen, scroll the tab bar to reveal it),
  or right-click a file-backed row to copy its full path without switching
  tabs.
  A toast says **Copied full path**. The menu visibly focuses its first
  enabled item when opened and supports keyboard navigation with
  **Up**/**Down** or **Left**/**Right** (wrapping at the ends),
  **Home**/**End**, **Enter**/**Space** to activate the focused item, and
  **Esc** (or **Menu** / **Alt+Menu** / **Shift+F10**, which dismiss any open
  popover rather than stacking a text-entry context menu on top of it) to
  dismiss.
  The menu hides the clicked
  tab's tooltip and the header title tooltip while open and returns focus to
  the active document when closed (a sole untitled tab has no tooltip or menu).
  On startup, when tabs are restored or opened from the command line, the tab
  bar automatically scrolls so the active tab header is visible. **Ctrl+W**
  closes only
  the active tab (prompting if dirty or reviewing); closing the sole remaining
  tab clears it in place to a fresh empty untitled tab without tab-bar
  transition flicker. **Ctrl+Q** or
  closing the window steps sequentially through each dirty tab or tab with
  uncommitted accepted review changes.
- **Folder Sidebar (`Ctrl+B` / `Alt+B` / `Ctrl+Alt+B` / `Shift+Ctrl+O`):** A collapsible folder-scoped
  sidebar, hidden until a folder is opened. Pressing **Ctrl+B** or choosing
  **Main Menu → Folder Sidebar** before a folder has been chosen opens an **Open
  Folder** dialog with a path entry, **Browse…**, and remembered recent folders
   when any remembered folders still exist on disk, or opens the built-in folder
  chooser directly otherwise (cancelling leaves the sidebar closed); once a
  folder is set, it toggles the sidebar open and closed directly. Pressing
  **Alt+B** toggles the Folder popover (revealing the sidebar first if a folder
  is already set, or falling back to **Ctrl+B**'s dialog/chooser when no folder
  is set yet). Pressing **Ctrl+Alt+B** opens the **Open Folder** dialog
  directly at any time (filtering out the currently open root folder from its
  recent list). The sidebar
  has a top bar aligned with the tab bar containing a current folder button
  showing the folder name with a trailing `/` (filling the available width, with
  a tooltip showing the
  full folder name only when ellipsized; clicking it opens a popover with
  clickable horizontal path breadcrumbs, a path entry with **Browse…**
  (`Shift+Ctrl+O`),
  and up to nine other recent folders with per-entry remove buttons (ten folder
  paths are remembered, including the current root, which is omitted from the
  list; the filesystem root is never remembered or listed as a recent folder;
  only explicit folder opens are added, while tree navigation and choices from
  this popover do not add entries). When a tree row had keyboard focus before
  this popover opened, choosing a folder from it selects and focuses the first
  row in the target folder. Right-clicking any breadcrumb segment or recent
  folder copies its full
  path). Both this popover
  and the **Open Folder** (`Ctrl+B`) dialog support keyboard navigation with
  **Up**/**Down** (wrapping across sections and rows), **Left**/**Right** (stepping
  within rows such as breadcrumbs, `entry ↔ Browse…`, and
  `recent folder ↔ hide button`), **Home**/**End** outside the path entry
  (moving to the first/last row), and
  **Delete** on a focused recent folder row to hide it. Right-clicking
  the current-folder button opens a context menu with **Copy folder name**,
  **Copy full path**, and **Open in Terminal** for that folder. Closing this
  menu returns keyboard focus to the previously focused work area. To the
  right of the folder button is an Up button that moves the sidebar to the
  parent folder. **Ctrl+Alt+Up** does the same whenever the Folder Sidebar is
  open. When the tree has keyboard focus, moving up selects and focuses the
  folder just left, or the first row when that folder is not listed (for
  example when it is hidden); otherwise focus stays where it was, such as
  in the editor or on the Up button. Both are disabled at the filesystem root
  and at the Trash root.
  The lazy-loading file tree scrolls without Adwaita's scroll-edge shadow
  gradients and is
  in the middle
  (automatically checking for folder changes every few seconds while open), and
  a bottom status bar with a recursive baseline-diff indicator on the left (a
  hollow `△` when no files under the folder have baselines, a green `▲` when all
  baselines are synced, or an amber `▲ × N` counting all files under the folder,
  including hidden files, whose live content differs from their baseline;
   the count refreshes in the background; clicking it refreshes the list and
   opens an **Unsynced baselines** popover of those files so you can open them directly) and right-aligned **Search**, **Hidden Files** eye, and **Trash**
  buttons. Clicking **Search** opens a popover with clickable
  horizontal path breadcrumbs at the top, a sortable table (**Name**,
  **Location**, **Size**, **Modified**, always grouping folders before files)
  with a pinned `..` parent-folder row, a
  live **Filter** input (matching relative path, name, and modification date;
  pressing **Enter** opens or enters the first match), a bold **Sync Sidebar** button
  (disabled when already viewing the sidebar's root folder), and a **Recursive**
  checkbox (unchecked by default, remembered for the session; when checked,
  walks subfolders while skipping common VCS/build directories such as `.git`,
  `node_modules`, and `target` unless browsed directly). Clicking a file opens
  it in a tab and closes the popover; clicking a folder, `..`, a breadcrumb
  segment, or a nested **Location** cell navigates inside the popover without
  changing the sidebar root (direct children show `.` in **Location**).
  Right-clicking any file, folder, `..`, nested **Location**, or breadcrumb
  segment copies its full path. Clicking **Trash** opens a popover listing items in the Linux Trash
  (`~/.local/share/Trash`) in a sortable table (**Name**, **Location**,
  **Deleted**, **Actions**) with **Restore**, two-click armed **Delete
  Permanently**, a live **Filter** input (matching item name, location, and
  deletion date), **Open Trash Folder in Sidebar**, and two-click armed **Empty
  Trash** controls. When browsing the Trash folder in the sidebar, trashed items
  appear faded (`0.5` opacity), and top-level trashed items replace
  **Rename or Move…** with **Restore** and label their two-click armed delete
  button **Delete Permanently** (removing `.trashinfo` metadata as well).
  The Trash popover covers only the home Trash
  (`$XDG_DATA_HOME/Trash`, normally `~/.local/share/Trash`). Items that GLib
  moves to a per-volume trash on another mount (such as a mounted drive's
  `.Trash-$uid`) are not listed there.
  Single-clicking an item selects it (keeping focus in the sidebar
  for keyboard shortcuts); clicking an item's leading icon (which shows a
  pointer cursor on hover) focuses that row and enters checkmark selection mode
  on it (or toggles items in and out once checkmark mode is active),
  **Ctrl+Click** on the sole selected item clears checkmark mode if active
  without deselecting it, and
  **Ctrl+Click**, **Shift+Click**, **Shift+Arrow**, and **Ctrl+A** build
  multi-selections (showing circled checkmarks and a theme-accent outline on
  checked items, thickened on the focused checked row; unmodified arrow
  navigation exits checkmark mode)
  for batch **Open** (files only), **Cut**,
  **Copy**, **Paste**, **Restore** (in Trash), and
   two-click armed **Move to Trash** / **Delete Permanently** (nested descendants of a
  selected folder are automatically deduplicated). Double-clicking a file or
  pressing **Enter** or **Space** on a file opens it in a tab (or focuses an
  existing tab), and with multiple files selected, **Enter** or **Space** opens
  every one of them in tabs, keeping keyboard focus in the sidebar.
  Double-clicking a folder or pressing **Enter** on it makes that folder the
  sidebar root and selects its first item, if any, while **Space**
  expands/collapses it. **Right** expands a collapsed folder, moves to its first
  item when already expanded, and from a file moves to the next row only when
  it belongs to the same parent folder. **Left** or **Backspace**
  collapses an expanded folder, otherwise selects its parent row when that row
  is in the current listing, and otherwise moves the sidebar root up one level
  while selecting the folder just left, or its first row when that folder is
  not listed. This fallback applies to a single focused row or an empty
  listing whose tree has focus, and does nothing for multi-selection or at the
  filesystem or Trash root. The tree is one Tab stop: Tab and
  Shift+Tab move to the next or previous control without clearing the selected
  row. A focused row uses shading only, never a blue focus outline, and the
  shading is hidden while focus is outside the tree and restored when focus
  returns. Clicking a
  folder's disclosure arrow expands/collapses and focuses it in one click. The
  active tab's file is shown in bold independently of sidebar selection.
  Dragging a file from
  an external file manager onto the tab bar or editor area opens it in a tab (or
  focuses its existing tab). Right-clicking a file opens a popover with **Open**, **Cut**, **Copy**,
   **Paste** (when
   an item is on the sidebar clipboard), **Rename or Move…**, **Copy file name**,
   **Copy full path**, and **Move to Trash**, which
   arms on the first click and moves the live item to Trash on the second.
  Comparing two files (via **Compare…** / **Ctrl+Alt+C**) opens both files side by side
  in a compare tab titled `⇄ left | right` with a file icon (and both full paths
  as the tooltip and pane headers). Opening the same pair in either order focuses
  the existing tab. Reviews reuse the Diff Mode keyboard and toolbar controls (`Up`/`Down`,
  `Right`/`Left`, `Enter`, `Esc`, **Inspect**, **Accept All**, and **Confirm**);
  **Confirm** writes the right-hand file in place using atomic replacement,
  refuses to write if either file is open in a dirty tab (**Save or discard
  `<name>` in its tab first.**), prompts **Overwrite** / **Cancel** if the
  right file changed on disk, and silently reloads a clean open tab of the right
  file. **Swap Sides** reverses the merge direction at the tab level (prompting
  to discard accepted changes if any are uncommitted). **F5** refreshes both
  files from disk (staying in Diff Mode even if the files are now identical).
  On window focus or when switching to an active file-comparison tab (including
  a Folder Compare tab drilled into a file pair), Based checks both files for
  external changes and prompts **Reload from Disk** / **Keep Current Text**
  (**Left file changed on disk**, **Right file changed on disk**, or **Both
  files changed on disk**; warning if reloading discards unconfirmed review
  changes). If a compared file is removed from disk (deleted or moved), Based
  prompts **Left file removed from disk** or **Right file removed from disk**
  (**Discard it or keep version in memory?**) with **Discard** / **Keep
  Current Text** so you can switch that pane to **No file** or keep the
  in-memory text; if both files are removed, it offers **Close Review** (in
  Folder Compare) or **Close Tab** (in standalone Compare Files) instead.
  Other read errors show an unavailable warning toast.
  If the two files already match when you compare them, Based opens
  the comparison tab and shows a neutral **Files are identical** toast.
  Confirming all changes writes the right-hand file, shows a success
  **Files are identical** toast, and stays in Diff Mode; **Esc** or **Close**
  closes the Compare Files tab (prompting first if accepted changes are
  uncommitted).
  Right-clicking inside a multi-selection keeps the selection and shows
   multi-item actions (**Open** when all selected items are files, **Cut**,
   **Copy**, **Create Baselines…** when no selected item is in Trash,
   **Restore** in Trash, and armed **Move to Trash (N)** /
    **Delete Permanently (N)**).
  Right-clicking a folder adds **Open in Terminal**,
  **Find in Folder…**, **New File…**, **New Folder…**, and (outside Trash)
  **Create Baselines…**. Comparing two folders (via **Compare…** / **Ctrl+Alt+C**)
  opens a Folder Compare tab (`left | right`) with a folder icon (adding `⇄`
  or `▲` while reviewing a file pair), a cancellable background
  scan, path bar with **Swap Sides** and **Refresh**, an eye icon menu button
  opening a popover with **Identical**, **Different**, **Left Only**, **Right
  Only**, **Issues** (covering **Type mismatch**, **Binary differs**, **Too
  large**, and **Unreadable**), and **Hidden** checkmark toggle rows (the eye
  button tints yellow when any status filter is unchecked; when no rows match
  the active filters, **No matching items** appears with a **Reset filters**
  button; when both folders are empty, **Folders are empty**), a linked copy
  split button (`<` / `>`, matching **Alt+Left** / **Alt+Right**, with each
  side disabled when the list is unfocused or the action does not apply),
  summary count pills
  (highlighting `N different` in yellow, error counts `N type mismatch` /
  `N binary` / `N too large` / `N unreadable` in red, and **Folders are
  identical** in green),
  and a flat, sortable list (which scrolls without Adwaita's scroll-edge
  shadow gradients) showing name, location, status, size, and modified
  date for both sides. The
  **Status** column shows compact color-coded symbols (`✔︎` green for
  **Identical**, `▲` yellow for **Different**, `◧` / `◨` grey for **Left only** / **Right only**, `▲` red for
  **Type mismatch** / **Binary differs**, and `⚠︎` red for **Too large** /
  **Unreadable**), with the full status text in a tooltip on hover. Differing
  file pairs over 16 MiB are flagged as **Too large** immediately during the
  scan, while identical ones stay **Identical**. The overview omits shared
  folders, flattens one-sided folders to their files (keeping empty one-sided
  folders and **Type mismatch** entries; each one-sided folder
  still counts as a single entry in the summary), shows a **Location** column
  (`.` for direct children), and lets you click any column header to sort
  (**Status** sorts differences before **Identical**, and missing sizes or
  dates sort last). Hovering any ellipsized
  cell shows its full untruncated text as a tooltip, and hovering a modified
  date always shows the full timestamp (`YYYY-MM-DD HH:MM`). Holding **Alt**
  switches the modified columns to show `HH:MM:SS` in place of the date. Pressing
  **Enter**, double-clicking, or choosing **Open** on a **Type mismatch** row,
  a **Too large** row, a **Binary differs** row, or an empty one-sided folder
  opens a read-only two-pane
  summary view with centered icon, label (`File`, `Folder`, `Broken link`, or
  `Other`), and metadata lines (size, type, symlink target for file symlinks,
  extra notes separated by a blank line such as `Too large to display (16 MiB
  limit)` or `Binary or non-UTF-8 file`, or recursive `N folders, M files`
  counts computed in the background for folders — including hidden entries and
  capped at `50,000+ entries`; modified timestamps stay in the pane header, and
  hovering a shortened or ellipsized pane-header path shows the full path as a
  tooltip),
  with no text editor, line numbers, or **Swap
  Sides**. Pressing **Enter** or double-clicking a `Different` file opens it in
  the normal text review view with **Swap Sides**; opening a `Left only` or
  `Right only` file shows its text on the present side and **No file** on the
  absent side, without **Swap Sides**. All whole-entry row views expose explicit
  left and right side actions directly: **Delete File** / **Delete Folder** and
  **Copy to Right** / **Copy to Left** on one-sided rows (deleting asks for
  confirmation and moves the entry to Trash with **Move to Trash**; in
  one-sided file views, **Right** triggers non-destructive **Copy to Right**
  and **Left** triggers non-destructive **Copy to Left**), and
  **Overwrite Left Side** / **Overwrite Right Side** on **Too large**,
  **Binary differs**, and supported **Type mismatch** rows (including
  file ↔ folder overwrites;
  unsupported special entries, broken symlinks, and symlinked folders omit
  that direction).
  **Esc** or **Close** returns to the overview, refreshes that row,
  and selects the next `Different` file. Right-clicking a row (or pressing
  **Menu** / **Shift+F10**) shows keyboard
  shortcuts and offers **Open** (`Enter`, for **Left only** / **Right only**
  entries, **Type mismatch**, **Too large**, and **Binary differs** rows) or
  **Compare** (`Enter`,
  for **Different** files), **Copy to Right** (`Alt+Right`, for **Left only**
  entries) or **Overwrite Right Side** (`Alt+Right`, for **Different** /
  **Binary differs** / **Too large** / supported **Type mismatch** pairs),
  **Copy to Left** (`Alt+Left`, for **Right only** entries) or **Overwrite Left
  Side** (`Alt+Left`, for **Different** / **Binary differs** / **Too large** /
  supported **Type mismatch** pairs), and **Refresh** (`Alt+F5`, refreshes that
  single row). Below a separator, pointer right-clicking a cell whose value is
  shared by at least one other visible row (ignoring missing `—` sizes and
  dates, matching modified columns by local calendar day and sizes by exact
  bytes, and omitted when that exact group is already selected) adds
  **Select Group (N)**; **Shift+right-clicking** a row or opening the menu from
  the keyboard (**Menu** / **Shift+F10**) instead shows a **Select Group**
  submenu listing every qualifying criterion for that row (**Name (N)**,
  **Extension (N)** — matching files case-insensitively by extension, omitting
  folders, extensionless files, and type mismatches — **Location (N)**,
  **Status (N)**, **Left Size (N)**, **Left Date (N)**, **Right Size (N)**,
  and **Right Date (N)**). Choosing one selects every matching visible row in
  multi-select mode while keeping focus on the targeted row.
  Overwriting an existing entry asks **Overwrite existing file?** or
  **Overwrite existing folder?** (**Cancel** / **Overwrite**);
  **Alt+Shift+Left** and **Alt+Shift+Right** overwrite without asking. Multiple
  rows can be selected independently of keyboard focus (plain click,
  **Ctrl**-click to toggle, **Shift**-click or **Ctrl+Shift**-click for ranges,
  **Up** / **Down** to move and select, **Shift+Up** / **Shift+Down** to extend,
  **Space** to toggle the focused row, **Ctrl+A** to select all visible rows,
  and **Escape** to clear selection while keeping focus). Greyish shading
  (other than hover) hides when keyboard focus leaves the list, while the
  single row with keyboard focus always shows greyish shading and a `2px`
  inset blue outline while the list has focus (even outside multi-select or when
  unselected after **Ctrl**-click, **Space**, or **Escape**). When two or more
  rows are selected, selected rows show bluish shading that persists even when
  keyboard focus leaves the list (this mode remains active when shrinking a
  multi-selection down to a single row, until a plain click, plain
  **Up**/**Down**, or **Escape** exits multi-select). **Alt+Left** / **Alt+Right**,
  the linked copy split buttons, and the row menu act on every eligible selected
  row sequentially in the background (with mixed selections skipping ineligible
  rows, and outer selected folders subsuming contained selected entries). A
  multi-row menu entry shows the planned count (e.g. **Copy 2 to Right**,
  **Overwrite 3 on the Right…**, or **Copy 3 to Right…** when mixed). When any
  item in a batch would overwrite an existing entry, one aggregate confirmation
  (**Overwrite N entries on the right?** / **on the left**) covers the entire
  batch (**Cancel** runs none; **Alt+Shift** bypasses confirmation). At most
  one rescan runs after a batch finishes, failed items are collected and
  reported together, and rows that still exist remain selected by path. Copy and
  replace operations run in the background, supporting regular files, file
  symlinks (copied as symlinks, never followed), and real folders (including
  file ↔ folder replacement). If a scan or copy takes longer than a brief
  moment, a spinner and
  **Scanning…** (with a red cancel icon button on the left) or **Copying…**
  (**Copying M of N…** during a multi-item batch)
  temporarily replace the summary counts inline in the filter bar so rows do
  not shift. **Identical**, **Unreadable**, unsupported **Type mismatch**
  combinations, and shared folders cannot be copied. **F5** rescans
  the folders (or refreshes the active pair or summary view). While the window is active, Based
  checks folder metadata periodically and highlights **Refresh** in blue when
  either folder changes on disk. With **Remember session state** enabled, open
  Compare Files and Folder Compare tabs (including each Folder Compare tab's
  **Identical** / **Different** / **Left Only** / **Right Only** / **Issues** /
  **Hidden** toggle
  states and sort column and direction) are restored on relaunch without
  altering recent comparison history; inactive comparison tabs defer reading
  files, folder scanning, and stale-folder checks until you select them
  (skipping any pair whose paths are no longer available and counting them
  toward the session-restore warning). **Create Baselines…** opens the modal **Create
  Baselines** dialog, which scans the selected folders recursively in the
  background (**Scanning files…**, updating once per second with the count of
  scanned files on longer scans) and presents a checkbox tree of every
  qualifying UTF-8 file (≤ 16 MiB, hidden files included, files that already
  have a baseline skipped silently, symlinked folders never recursed into).
  Heavy build and VCS directories (`.git`, `.svn`, `.hg`, `node_modules`,
  `target`, `dist`, `build`, `venv`, `.venv`, `__pycache__`) appear unchecked
  and collapsed unless selected directly as a root. Folder rows show
  `checked/total` counts and mixed/checked/unchecked state. When any scanned
  files already have baselines, the footer shows a stacked-documents icon with
  `× N` counting how many were skipped (`× N+` when the scan was truncated),
  with the full count as a tooltip (`N files already have baselines` /
  `1 file already has a baseline`, prefixed `At least` when truncated). If no files
  qualify, the dialog shows **No files need a baseline** with a **Close**
  button; if the scan hits its entry cap, a note (`Only the first N files were
  scanned.`) appears beneath the tree. Activating **Create Baselines (N)**
  (**Create Baseline (1)** when one file is checked) writes each baseline from
  its current saved disk content without overwriting any existing baseline,
  toasts `Created N baselines` (or `Created baseline for "name"`), and reports
  any per-file errors in **Could not create some baselines**. **Open in Terminal**
  uses the clicked folder. Right-clicking empty space in the list opens a
  **New File…** / **New Folder…** popover (plus **Paste** and **Collapse All**
  when applicable) for the root folder. When the sidebar list has focus,
  **Ctrl+X** / **Ctrl+C** / **Ctrl+V** cut, copy and paste (briefly flashing
  the targeted rows' selection shading off to acknowledge Cut/Copy, keeping Cut
  rows dimmed until pasted or cancelled, and auto-suffixing `(copy)` on name
  collisions without cloning baselines), **Esc** cancels a
  pending Cut, then exits checkmark mode or collapses a multi-selection to the
  focused row, and then clears the selection and returns keyboard focus to the
  active editor (or Find bar, Markdown Preview, or Diff Mode pane) without
  hiding the sidebar (also works from sidebar top-bar and status-bar buttons
  when no popover is open; moving focus away from the sidebar to the editor,
  Find bar, Markdown Preview, or Diff Mode also clears the sidebar selection),
  and **F2** renames a single selected item. The **Menu** key (or
  **Shift+F10**) opens the context popover for the current selection.
  Right-click and keyboard opening visibly focus the first enabled action.
  **Up**/**Down** move through enabled actions and wrap at the ends, and
  **Home**/**End** jump to the first or last action.
  **Enter** or **Space** activates the focused action. **Delete** opens the
  popover with its Trash or permanent-delete action already armed and focused.
  **Esc** dismisses the popover and returns focus to the sidebar list. Renaming
   or moving a file or folder carries along its baseline(s), updates any open
   tabs, and relocates any associated Run Script presets, drafts, and pins. A move cannot replace an existing destination or take a path already
   owned by another tab, even when that tab's file is missing. In a batch, items
   that can move still do so; failures are listed in **Could not move some items**.
   Moving an item to Trash deletes its associated baseline(s) and closes
  clean tabs for it automatically while keeping dirty tabs open (blocked while
   an affected tab is in Diff Mode). Restoring a file does not restore its
   baseline. Based's scratchpad backing files and their parent directories
   cannot be moved or trashed from the sidebar; use **Save a Copy…** to export
   a scratchpad. **Find in Folder…** always starts in the clicked folder.

## Scratchpads

The **Open File** header button has a row of five color swatches below Recent
Files. Choose red, amber, green, blue, or violet to open its scratchpad. The
tab shows only the matching swatch. The window header shows a name like
**Red Tab**, preceded by `○` when saved or `●` when there are unsaved edits.
Choosing the same color again focuses its existing tab. The swatch buttons
also work with the keyboard: Tab to one and press Space or Enter.

By default, scratchpads save about five seconds after you stop editing. **Ctrl+S**
saves immediately; closing a scratchpad tab or quitting saves any pending edits.
Closing a tab keeps its text. After restarting Based, scratchpads reopen
automatically while **Remember session state** in Behavior is on (the default);
with it off, choose the color again to reopen a scratchpad. To clear a
scratchpad, delete its text and let the empty text save. Untitled tabs still use
the usual save prompt.

**Save a Copy…** (**Ctrl+Shift+S**) writes the current text to an ordinary file
and leaves the scratchpad open. It suggests a name like `Red Tab.txt`.
Scratchpads don't appear in Recent Files and don't support Rename or Move or
Diff Mode. If saving fails, the scratchpad keeps its unsaved indicator and
your edits. If a save fails while closing, **Cancel** keeps the tab open so you
can retry or save a copy; **Discard Unsaved Changes** closes it and leaves the
last saved text on disk.

Scratchpads are local to your Based installation and stored under
`$XDG_DATA_HOME/based/scratchpads/` (normally `~/.local/share/based/scratchpads/`).
Based writes small edits to a private journal and periodically folds them into
the UTF-8 `.txt` checkpoint. Keep both files together when backing up a
scratchpad, or use **Save a Copy…** for a standalone text file with the latest
edits. The usual 16 MiB limit applies.

## Using the editor

**ChromeOS/Baguette focus:** Linux apps launched from the ChromeOS launcher may
open in the foreground without keyboard focus on Baguette-based ChromeOS. This
is a platform-wide issue; click the window to focus it. See the development
notes for details and workarounds.

Scrolling the editor, Markdown Preview, or a process log does not paint
Adwaita's scroll-edge shadow gradients on any edge.

- Open files with **Ctrl+O**, **Alt+O**, or the header-bar **Open File** button. **Ctrl+O**
  shows the chooser directly. **Alt+O** and the header-bar
  button toggle a menu: its first row has a path field and a **Browse…**
  button, followed by up to ten recently opened file paths, newest first. Type
  an absolute path or `~/...`, or a path relative to the current document's
  folder (falling back to the open Folder Sidebar root, then home), and press
  Enter to open it. **Browse…** opens the chooser. A directory or device
  opens the chooser at that location. A missing or unreadable path
  flashes the field red for a second and keeps the menu open so you can try
  again; content errors (invalid UTF-8, NUL byte, too large) show a dialog.
  **Up**/**Down** wrap across the path row, recent files, and scratchpad
  swatches; **Left**/**Right** step within a row (leaving the path field at its
  start/end edges), **Home**/**End** jump to the first/last row outside the path
  field, and **Delete** hides a focused recent entry. The
  button's **Open File (Alt+O)** tooltip is hidden while this menu is showing.
  Each recent entry shows the file name in bold on
  the first line and its directory path in smaller, dimmed text below, ending
  with a slash; if either line is ellipsized, hovering shows the full path as a
  tooltip. Directories under your home folder are shortened to `~/...`; the
  stored paths stay absolute. Right-clicking a recent entry copies its full path
  to the clipboard without closing the menu. Each entry has a right-aligned hide
  icon (`×`); clicking it removes just that entry immediately,
  without confirmation. Choosing the rest of the entry opens the file.
  Based opens files in tabs, reusing the active tab only if it is an untouched,
  empty untitled document. Opening another file leaves the current draft or
  review in its tab. If the file is already open in another tab, Based selects
  that tab. A newly opened or reloaded document starts with the cursor and
  scroll position at the top.
  Opening the file already loaded in the active editor tab — or choosing
  **Reload** (**Ctrl+R**, main menu) on a file-backed tab (disabled for
  untitled tabs, scratchpads, and Diff Mode) — reloads it from disk.
  A dirty document first asks **Reload from disk?** with the body
  **The document has unsaved changes.** and offers **Cancel** or
  **Reload from Disk**. A clean document reloads when the disk
  text differs. When the disk text is identical, nothing is replaced and a
  toast says **Document is identical with its file on disk**, preserving the
  cursor, scroll position and undo history. Reloading preserves literal tabs
  and the tab's **Read Only** setting.
  Recent paths are kept in `$XDG_DATA_HOME/based/recent` (normally
  `~/.local/share/based/recent`). A missing file is removed only when the
  Open menu is used, so opening the editor does not scan the list at startup.
  Paths on a temporarily unavailable shared volume are kept; renaming or
  moving a file or using Save As updates the list to its new path. Only
  absolute UTF-8 paths without control characters are remembered.
- **File and Folder Chooser:** All file and folder browsing actions (Open File,
  Save As, Rename or Move browse, Open Folder, Insert Path / Folder Path / Text
  from File, Find in Files, and Run Script) use Based's built-in themed chooser
  dialog instead of the system file chooser. It provides Back/Forward/Up
  navigation (`Alt+Left`, `Alt+Right`, `Alt+Up`), clickable path breadcrumbs
  that switch to an editable path entry (`Ctrl+L`), live folder filtering
  (`Ctrl+F`), a **Show Hidden Files** toggle (`Ctrl+H`), **New Folder**
  (`Ctrl+Shift+N`), a Places sidebar (including current sidebar/document
  folders, ChromeOS shared mounts under `/mnt/chromeos` when present, and
  recent folders), and sortable **Name**, **Size**, and **Modified** columns.
  Sort column, sort direction, and **Show Hidden Files** are persisted in
  `$XDG_DATA_HOME/based/file-chooser`. Save As asks **Replace existing file?**
   before overwriting an existing file. Based rechecks the destination before
   writing and asks you to choose it again if it detects a change. Saving to a
   new path requires a filesystem that supports publishing without replacement.
- **Copy Selected Text** (copy icon immediately right of Open File) copies the
  editor selection, or the selection in the last-focused visible Diff Mode or
  inspection pane, through the clipboard API. It omits display-only diff markers
  and works for read-only text too, keeping the selection. A toast says
  **Copied 3 characters to clipboard**, or **Copied 45 characters (6 lines) to
  clipboard** for multiple selected lines. Counts use Unicode characters, not
  bytes; a selection ending at the start of a line does not count that line.
  Singular counts read **Copied 1 character to clipboard**. With no selection
  in the editor, or in a Diff Mode, Compare, or inspection pane, it selects the
  whole active buffer or pane first, so the copied range is visible, and then
  copies it; an empty buffer says **No selected text to copy!** (the clipboard
  is left unchanged). After content reaches the clipboard the copy icon briefly
  becomes a
  checkmark for about one second; this covers the button, Ctrl+C, the
  right-click Copy, and the tab context menu's **Copy file name** / **Copy full
  path**. A warning leaves the icon unchanged. Review highlighting alone is not
  a text selection. In the editor native Ctrl+C is unchanged and shows no
  toast; Diff Mode panes intercept the copy signal only to leave out
  display-only markers.
- Start a new document with **Ctrl+N** or the header-bar button beside Open.
  It opens a new empty untitled tab and selects it; no prompt is shown and no
  existing document is touched. New File also works in Diff Mode, because it
  opens another tab.
- Save with **Ctrl+S**, Save As with **Ctrl+Shift+S**. Successful saves clear
  the unsaved indicator without showing a toast. Save As and Rename or Move
  are unavailable on the tab while Diff Mode is showing. When a file that has a baseline is saved
  under a new path, Based offers to copy the baseline to the new file
  (**Copy Baseline**); the original keeps its own. If the chosen path is
  already open in another tab, Save As is refused with **Could not save**
  and `That file is already open in another tab.` and neither document
  changes. Saving onto the current tab's own path uses the same
  external-change check as **Save**.
- Rename or move the open file with **F2** or **Rename or Move…** in the File
  menu. Enter a new name to rename in place, or a path to move it (absolute,
  relative to the file's folder, or starting with `~/`; a folder keeps the file
  name). The destination folder must exist, and an existing live destination is
  never overwritten. The file, its baseline, and any associated Run Script
  presets, drafts, and pins move together; the moved baseline can replace an
  orphaned baseline at the destination. Unsaved edits are
  untouched. Unavailable in Diff Mode. For an untitled document, this opens
  Save As instead.
- In the Rename or Move dialog, **...** (to the right of the input field) opens a file browser (starting in the
  file's folder) to pick the new folder and name; the chosen path is filled into
  the field and nothing happens until you press **Rename**.
- **Insert** (**Alt+I** or **Alt+Ins** in an editable editor tab, or the right-click menu's
  **Insert** submenu — whose `< Insert` header row shows an `Alt+I` hint pill)
  groups
  **Emoji**, **Symbol…**, **File Path…**, **Folder Path…**, and **Text from
  File…**. Pressing **Alt+I** (or **Alt+Ins**) opens a standalone popover at the caret with just
  those five items (clearing any Alt-held overlays and returning focus to the
  editor when closed); it is unavailable in read-only documents, Diff Mode,
  Markdown Preview, or when focus is outside the editor.
  - **Emoji** opens GTK's emoji chooser at the cursor.
  - **Symbol…** (**Alt+.**) opens a paged 4×4 symbol picker with a category
    dropdown (**Common**, **Punctuation & Quotes**, **Arrows**, **Math &
    Logic**, **Greek**, **Currency**, **Fractions & Superscripts**, and
    **Checklists & Shapes**). Unused slots on shorter pages remain disabled in
    place to keep the dialog size steady, and the last chosen category is
    remembered for the session. Clicking a symbol inserts it immediately,
    replaces any selection, and is one undo step.
  - **File Path…** inserts the absolute path of a chosen file; **Folder Path…**
    inserts the absolute path of a chosen folder. The path is inserted at the
    cursor or replaces the current selection, stays selected, and the whole edit
    is one undo step. Nothing is read, so file size, contents and folder
    permissions do not matter.
  - **Text from File…** inserts the whole contents of a chosen file at the
    cursor or replaces the current selection. The inserted text stays selected,
    and the whole edit is one undo step. Tabs are preserved, a leading BOM is
    dropped, and line endings are converted to match a document that uses one
    style. Files over 1 MiB ask for confirmation. Files over 16 MiB, folders and
    non-UTF-8 files are refused. An empty file inserts nothing.
  All **Insert** actions are unavailable in read-only documents and in Diff Mode.
- **Spelling suggestions** (editor context menu): select a word and right-click
  (or press **Menu** / **Shift+F10**). If **Manage App… → Behavior → Spell
  Check Language** is set to a dictionary language and the trimmed selection
  is a single word with suggestions, a **Spelling** submenu is added at the
  bottom of the menu in its own section with up to ten suggestions (its submenu
  header shows an **F12** hint pill). Whitespace and surrounding punctuation
  around the selection are trimmed only for lookup: choosing a suggestion
  replaces just the word, preserves that whitespace and punctuation, puts the
  cursor after the replacement, and is one undo step. Correctly spelled words,
  multi-word selections, read-only tabs and
  Markdown Preview have no **Spelling** action; Diff Mode panes and process
  output keep their own menus. Press **F12** to select the next unrecognized
  word and **Shift+F12** for the previous one (wrapping around silently); if a
  single unrecognized word or term is already selected while the **Spelling**
  menu is hidden, **F12** / **Shift+F12** opens the menu for that selection
  first instead of moving away. The
  **Spelling** menu opens in the top-right corner of the editor, sharing the
  Alt-revealed Back/Forward buttons' top-right corner (the active view's
  vertical scrollbar stays thin while either is showing, and both move below
  the Find/Replace bar while it is open), and updates in place on repeated
  **F12** / **Shift+F12** presses without flickering (**Esc** closes it). Its
  first row shows the selected word dimmed (non-clickable and
  non-focusable) with a compact undimmed **+** button beside it to add the word
  to your personal dictionary (showing an `Added "<word>" to dictionary` toast)
  and advance to the next unrecognized word,
  followed by up to ten suggestions (if any). Choosing a suggestion replaces
  the word shown in the popover as one undo step, even if focus moving into the
  popover dropped the editor selection. URLs,
  paths, email addresses, tokens with digits or underscores, and mixed-case
  identifiers (such as `camelCase`) are skipped. Pressing **F12** or
  **Shift+F12** in an editable editor tab while **Spell Check Language** is
  **Off** shows a **Spell Check Language is Off** warning toast; navigation is a
  no-op in read-only tabs, Diff Mode, Markdown
  Preview or process output. Press **Ctrl+F12** to open the active language's
  personal dictionary in a tab (or show a **Spell Check Language is Off**
  warning toast when spelling is **Off**). The right-click **Spelling** submenu
  remains suggestions only (no underlines or background checks).
- Find with **Ctrl+F**; if a short single-line selection exists in the editor,
  it pre-populates the Find field (selected so typing immediately replaces it).
  All matches are highlighted live while the bar is open, with a match counter
  (`3 of 12` or `No matches`) beside the field. Incremental search starts near
  the cursor rather than jumping back to line 1. Press **Enter** or **F3** (or
  the down arrow button) for the next match, and **Shift+Enter** or
  **Shift+F3** (or the up arrow button) for the previous match; **F3** and
  **Shift+F3** keep working even after the Find bar is closed. Toggle **Aa**
  (Match Case) or **W** (Whole Word) in the bar. **Esc** closes
  the Find/Replace bar from anywhere in the window, unless a dialog or menu is
  open, clears match highlights, and returns focus to the editor.
  Ordinary typing never opens Find. Cancelling Open File restores editor focus.
  Focus also returns after the unsaved-changes prompt closes, after the main
  menu or the Open menu is dismissed, or after closing **Manage App…**. In Diff Mode it returns to a
  visible pane instead; Find and newly opened dialogs retain their own focus.
- **Replace…** (**Ctrl+H**, main menu, or the expand arrow at the left of the
  Find bar) adds a replacement field to the Find bar; pressing **Ctrl+H** while
  Find is already open with a query focuses the Replace field directly.
  **Replace** (**Enter** in the Replace field) changes the selected match and
  finds the next; if the selection is not a match, it only finds the next match.
  **Replace All** (**Ctrl+Enter** in the Replace field) changes every
  non-overlapping match in the document and reports the count. Each operation
  is one undo step. An empty replacement deletes matches; an empty search or
  zero matches disables Replace and Replace All. Matching is literal (no regex),
  case-insensitive unless **Aa** (Match Case) is active, respects **W** (Whole
  Word), and wraps at the ends of the document. You can paste literal tabs into
  either field. Replace is disabled for read-only documents and in Diff Mode; Find
  remains available for read-only documents and is disabled in Diff Mode.
- **Find in Files…** (**Ctrl+Shift+F**, main menu) opens a dialog to search
   UTF-8 text files in a folder. On first use it starts in the Folder Sidebar
   root if set, otherwise the current document's folder, then your home
   directory. The **Recursive** checkbox
  at the end of the filters row, below **Browse…**, is checked by default and
  has the tooltip **Include subfolders**. Uncheck it to search only files directly in the
  selected folder the next time you click **Search**. Input fields and toggles
   are remembered when the dialog is closed and reopened during the session.
   **Find in Folder…** overrides the remembered folder and keeps other options.
  A short single-line selection in the editor pre-populates the query.
  Toggle **Aa** (Match Case) or **W** (Whole Word), and optionally
  narrow results with comma-separated **Files** (for example `*.rs, *.md`) and
  **Exclude** globs. Common dependency/build folders (`.git`, `node_modules`,
  `target`, `dist`, `build`, `venv`, `__pycache__`) and binary or oversized
  (>16 MiB) files are skipped automatically; up to 1,000 matches are shown,
  grouped into collapsible per-file sections (collapsed by default) with each
  file's match count beside its name. Queries are limited to 16 KiB. For files
  open with unsaved changes, a copy of the in-memory text taken at search start
  is used instead of the disk file (marked `unsaved` beside the match count).
   Searches run asynchronously and can be stopped with **Cancel**. A root
   folder that cannot be read produces **Search failed**. The results summary
   counts unreadable or unavailable entries skipped during the search; if
   there are no matches and some entries were skipped, it shows **Search
   Incomplete**. Each matching line appears once, with a bounded preview that
   shows tabs as `→`. Click a bold line number to cycle and center that line's
   matches, or click the preview to open or raise the file. Both controls
   also accept Tab followed by Space or Enter. Based checks the highlighted
   match at its original line and column, using the original search options.
  If it no longer matches, the selection is left alone. The toast says
  **Aborted stale search** and the Find in Files status bar says **This match
  is out of date. Search again to refresh results.** If the target is in Diff
  Mode, Based says **Leave Diff Mode to jump to the search
  match**. The dialog stays open unless the result jumps within the searching
  window. Find in Files is available in Diff Mode as well.
- Click or drag the line-number gutter to select whole lines. The same works
  in either full Diff Mode pane.
- Go to Line with **Ctrl+G** or **Ctrl+L** (out-of-range numbers are clamped). It is
  unavailable in Diff Mode.
- Toggle **Word Wrap** with **Alt+Z** (or **Alt+W**) or in the main menu. It starts checked in each new tab.
  When off, long editor lines scroll horizontally. The setting is per tab,
  works on read-only documents, and is disabled in Diff Mode.
- Toggle **Fullscreen** with **F11** (works in both editing mode and Diff
  Mode).
- **Format** (**Alt+F** in an editable editor tab, or the right-click menu's
  **Format** submenu — whose `< Format` header row shows an `Alt+F` hint pill)
  groups
  **Edit Indentation**, **Trim Whitespace**, **Change Case**, **Wrap
  Lines**, and **Sort**. Pressing **Alt+F** opens a standalone popover at the
  caret with just those five submenus (clearing any Alt-held overlays and
  returning focus to the editor when closed); it is unavailable in read-only
  documents, Diff Mode, Markdown Preview, or when focus is outside the editor.
- **Format → Edit Indentation** (right-click menu or **Alt+F**) changes the leading ASCII spaces or tabs of the
  lines the selection touches, or of the whole document when nothing is
  selected. Each indented line keeps its own style. If a target line's prefix
  mixes spaces and tabs, the command names the line and leaves the entire
  selection or document unchanged. Each operation is one undo step, keeps line
  breaks untouched, and is unavailable for read-only documents and in Diff Mode.
  - **Double** (**Ctrl+]**) doubles the count of leading spaces or tabs and
    **Halve** (**Ctrl+[**) halves it. Double does nothing (with a toast) if
    every target line has no indentation; Halve does the same, and also refuses
    if any target line has an odd number of leading spaces or tabs, naming the
    first such line. A single tab cannot be halved.
  - When the selection spans multiple lines, four additional items appear at
    the top of the submenu with their keyboard hints:
    - **Add Space** (**Space**) adds one ASCII space to every target line,
      including truly empty ones, regardless of **Indentation Character** and
      **Spaces per Indent**. If any target line starts with a tab, it names the
      line and leaves the entire selection unchanged.
    - **Remove Space** (**Shift+Space**) removes one ASCII space only if every
      participating line starts with at least one space; otherwise it silently
      does nothing. If any target line starts with a tab, it names the line and
      leaves the entire selection unchanged.
    - **Increase** (**Tab**) adds one step to every target line, including
      truly empty ones. A step is **Spaces per Indent** spaces or one tab. For
      unindented lines, it uses the app's **Indentation Character**.
    - **Decrease** (**Shift+Tab**) removes one step only if every participating
      line has enough indentation; otherwise it silently does nothing. Empty
      lines inside the selection participate and block the operation.
- **Format → Trim Whitespace** (**Alt+Del** in an editable
  editor tab when whitespace can be trimmed, or right-click / **Alt+F** — whose
  `< Trim Whitespace` header row shows an `Alt+Del` hint pill) has four
  operations on the lines the
  selection touches, or on the whole document when nothing is selected.
  **Alt+Backspace** directly performs **Trailing** in an editable editor tab.
  A blank
  line is empty or contains only spaces and tabs. Each item is greyed out when
  it would do nothing; the submenu heading is greyed out when all four are
  unavailable. Each operation is one undo step, reports the affected count in a
  success toast, and is unavailable for read-only documents and in Diff Mode.
  - **Leading** removes the leading ASCII spaces and tabs from each target line.
  - **Trailing** removes the trailing ASCII spaces and tabs from each target
    line.
  - **Blank Lines (strip)** keeps each blank target line but removes all ASCII
    spaces and tabs from it, leaving the line break.
  - **Blank Lines (remove)** deletes every blank target line.
  Example toasts include `5 leading whitespace characters were removed`,
  `3 blank lines were removed`, and
  `3 blank lines were stripped of 5 whitespace characters`.
- **Format → Change Case** (**Alt+C** in a non-empty editable editor tab, or
  right-click / **Alt+F** — whose `< Change Case` header row shows an `Alt+C`
  hint pill) transforms the selected text — or the whole
  document when nothing is selected — via **All Upper Case**, **All Lower Case**,
  **Invert Case**, or **Title Case** as a single undo step (keeping a selection
  selected, or preserving the cursor position when operating on the whole
  document). The submenu is greyed out for empty or read-only documents and in
  Diff Mode.
- **Format → Wrap Lines** (**Alt+Enter** in a non-empty editable editor tab, or
  right-click / **Alt+F** — whose `< Wrap Lines` header row shows an
  `Alt+Enter` hint pill) hard-wraps or unwraps plain-text paragraphs
  (runs of non-blank lines separated by blank lines) across the lines the
  selection touches, or the whole document when nothing is selected. Each
  operation is one undo step (keeping a selection selected, or preserving the
  cursor position when operating on the whole document) and is unavailable for
  empty or read-only documents, in Diff Mode, and in Markdown Preview.
  - **Max Width** shows an inline non-selectable positive integer field
    (default `80`, remembered for the session). Click the width field (or
    navigate to it with the keyboard) to focus it, then type digits (or use
    **Backspace**, **+**, or **-**) to adjust the width without altering the
    document or editor selection; click **Max Width** outside the field or press
    **Enter** / **Space** to apply. Lines within each paragraph are joined and
    re-broken at word boundaries to stay within that column width (measuring
    literal tabs at **Tab Width** without converting them to spaces), preserving
    each paragraph's leading indentation, blank lines, and line-ending style;
    words longer than the width are kept intact.
  - **Unwrap** removes hard line breaks inside each paragraph, leaving blank
    lines and each paragraph's leading indentation intact.
- **Format → Sort** (**Alt+S** in an editable editor tab with at least two
  lines, or right-click / **Alt+F** — whose `< Sort` header row shows an
  `Alt+S` hint pill) reorders or deduplicates the lines the selection touches,
  or the whole document when nothing is selected. Each operation is one undo
  step, keeps a selection selected (or preserves the cursor position when
  operating on the whole document), preserves slot line endings (so a missing
  trailing newline stays at the end), and shows an informational toast if
  nothing would change (for example `Lines are already sorted`,
  `No duplicate lines found`, or `Lines are unchanged`). It is unavailable for
  single-line, empty, or read-only documents, in Diff Mode, and in Markdown
  Preview.
  - **Ascending** and **Descending** submenus each offer:
    - **Case-Insensitive** — case-insensitive order with an exact-text
      tie-break.
    - **Case-Sensitive** — exact Unicode code point order.
    - **Natural** — case-insensitive order comparing runs of ASCII digits
      numerically (for example `item2` before `item10`).
  - **Reverse Order** reverses the target lines.
  - **Remove Duplicates** removes exact duplicate lines, keeping the first
    occurrence and reporting the count in a toast (for example
    `2 duplicate lines were removed`).
- **EOL Conversion** (click the status-bar line-ending field) converts every line ending in the document to
  Windows (CRLF) or Unix (LF), including mixed endings. The popover omits any
  target that would be a no-op (showing only **Windows (CRLF)** for `Unix (LF)`
  files, only **Unix (LF)** for `Windows (CRLF)` files, and both for `Mixed`
  files). It is one undo step and leaves the document with unsaved changes. It
  is unavailable in Diff Mode, and the status-bar field is dimmed and disabled
  for read-only documents or documents with no line breaks.
- A status bar under the editing area shows
  `bytes: <n>  chars: <n>  lines: <n> | Ln: <line>  Col: <col>  Pos: <byte pos>`
  on the left, and the line-ending style (Unix (LF), Windows (CRLF) or Mixed),
  `UTF-8` and the mode (`INS`, `OVR` after pressing Insert, or `RO` for a
  read-only file) on the right. Numbers use thousands
  separators (for example `bytes: 12,507`). `bytes` is the UTF-8 size of the
  current text, including unsaved edits, and `chars` is its character count.
  Ln, Col and Pos are 1-based; Col counts characters and Pos
  counts bytes. While text is selected, `Sel:` replaces `Pos:` and shows the
  number of bytes selected and the number of lines the selection touches
  (for example `Sel: 1,234 bytes, 4 lines`); a selection that ends at the very
  start of a line does not count that line. When the whole document is
  selected, `Sel:` reads `All` instead of the counts.
  The whitespace indicator shows the highest applicable condition, in this
  order: red `◪` (**Find mixed indentation**), yellow `◪` (**Find mixed
  whitespace**), red `■` (**Find non-empty blank line**), yellow `■` (**Find
  trailing whitespace**). A green `■` means **No whitespace issues** and does
  nothing when clicked. Mixed whitespace is any contiguous run containing
  both ASCII spaces and tabs; mixed indentation is a mixed run at the start
  of a line.
  Click to select the next applicable range, scrolling into view and wrapping
  at the end. In the editor, **Ctrl+Space** selects the next range of the type
  currently shown by the indicator and **Ctrl+Shift+Space** selects the
  previous one, wrapping at the start or end; while Alt is held the indicator
  shows the secondary type, so **Ctrl+Alt+Space** and **Ctrl+Alt+Shift+Space**
  target that type. With no whitespace issues the shortcuts do nothing. If at
  least two finds are available, hold Alt to swap the indicator to the
  next-highest-priority find and click, or right-click the indicator to open a
  popover listing all applicable finds in priority order, each with its
  indicator symbol. Clicking a row runs the find and leaves the popover open
  without taking keyboard focus from the editor; press Esc, click outside, or
  right-click the indicator again to close it. The popover also closes when you
  switch tabs or leave the window, and the indicator’s tooltip is hidden while
  the popover is open. All four finds work in read-only documents and do
  nothing in Diff Mode.
  When the document has a baseline that differs from its live content, a
  yellow `▲` appears to the left of the whitespace indicator with the
  tooltip **Compare with baseline**; clicking it enters Diff Mode.
  Clicking the line-ending field
  opens an **EOL Conversion** popover with the Windows (CRLF) / Unix (LF)
  conversion choices, clicking the mode field (`INS`, `OVR` or `RO`) opens
  the **MODE** popover: **Read Only** (toggled with **Alt+R**) and
  **Markdown Preview** below it (toggled with **Alt+P**; unavailable in
  Diff Mode and while a command is running). Each item shows a checkmark
  after its label while its mode is on. Locking and unlocking do not change
  the text. A blocked edit
  in the read-only editor opens a separate warning popover above the mode
  field outlining the **Read Only** entry in yellow
  without moving keyboard focus. It closes after about two
  seconds; another blocked edit restarts the timer. Clicking anywhere
  outside the warning closes it without passing the click through to the
  control underneath (a second click on the mode field opens the normal
  **MODE** popover). On strictly read-only tabs (command output and
  built-in reference documents) the same warning appears, but the outlined
  **Read Only** entry is an inert label: normal colours, no checkmark or
  **Alt+R** hint,
  and unclickable — it explains the refusal without offering to unlock,
  and **Alt+R** is disabled too. The normal **MODE** popover omits that
  inert entry whenever **Markdown Preview** is there to show instead.
  After the cursor
  fields, `31 seconds ago` shows how long ago your last edit was, in
  a single unit (seconds, minutes or hours), with **just now** shown during the
  first second instead of `0 seconds ago`. Opening, reloading, or successfully
  saving hides the field until the next edit. This includes scratchpad
  autosaves that save changes. **Save a Copy…** leaves the timer in place.
- **Literal tabs:** Files containing tabs open normally, and tabs are preserved
  on save and in pasted or dropped text. With no selection, **Tab** inserts
  **Spaces per Indent** spaces (two by default) in Space mode, or one literal
  tab in Tab mode. In overwrite mode the insertion replaces the next character
  on the line, if there is one.
  **Tab** indents every touched line in a selection, including truly empty
  lines. **Shift+Tab** removes one indentation step from every touched line, or
  from the current line if nothing is selected, only if every participating
  line has a full step to remove; otherwise it silently does nothing. When a
  selection spans multiple lines, **Space** adds one ASCII space to every
  touched line (including truly empty ones) and **Shift+Space** removes one
  ASCII space only if every participating line starts with at least one space;
  otherwise it silently does nothing. Like **Add Space** and **Remove Space**,
  multi-line **Space** and **Shift+Space** refuse tab-indented lines.
  **Alt+Space** and **Alt+Shift+Space** perform the same one-space add and
  remove operations on a multi-line selection while skipping truly empty lines
  (unindented non-empty lines still block **Alt+Shift+Space**; some desktop
  environments capture **Alt+Space** for the window menu). These
  operations keep each line's indentation style and refuse a prefix that mixes
  spaces and tabs, just like **Edit Indentation**. With **Auto Indentation**
  enabled, **Enter** copies the preceding line's indentation, including literal
  tabs; pressing **Backspace** immediately afterward (with no other input,
  selection, or cursor move) deletes all of that auto-inserted indentation in
  one undo step, and pressing **Enter** again immediately strips the blank line's
  auto-inserted whitespace while keeping the new line indented. To type tabs in
  a Makefile, choose **Tab** under **Manage App… →
  Behavior → Indentation Character**.
- **Markdown Preview** (**Alt+P**, **Ctrl+Shift+M**, or the status bar's
  **MODE** popover item, which shows the `Alt+P` shortcut) toggles any tab
  between plain-text editing and a native, read-only monospace presentation
  view. Preview renders headings, emphasis, strikethrough, inline and fenced
  code, lists, task lists, blockquotes, horizontal rules, GFM tables, and
  clickable links (opening web links in the system browser and relative file
  links in a tab). **Find** (**Ctrl+F**, **F3** / **Shift+F3**), text
  selection, **Copy Selected Text**, and a read-only **Copy** / **Select All**
  context menu (right-click, **Menu**, or **Shift+F10**) work in preview; editing actions,
  Replace, Go to Line, and Word Wrap are disabled while preview is active.
  Clicking the **Markdown Preview** label at the right of preview's status
  bar exits preview. Markdown Preview is unavailable while Diff Mode is
  active or a command is running; on a command-output tab it previews the
  finished output (relative links resolve against the command's working
  directory).
- **User Guide** (**F1** or main menu) opens a built-in
  `User Guide.md` tab in Markdown Preview with a Getting Started overview and
  keyboard shortcut tables (toggle with **Alt+P** or **Ctrl+Shift+M** to
  view its raw Markdown). Pressing **F1** again while it is open
  focuses the existing tab. The Run Script guide (`scripts.md`) likewise opens
  in Markdown Preview by default. Both built-in reference tabs are strictly
  read-only: they cannot be unlocked with **Alt+R** or the **MODE** popover
  (a blocked edit shows the **Read Only** entry as an inert label with no
  shortcut hint), because their text is embedded in the application
  rather than backed by a file. **Save As**
  saves such a tab to a file, and the saved copy is an ordinary editable
  document. A real file named `scripts.md` opened from disk is unaffected
  and toggles read-only like any other document.
- **About Based** (menu) shows the **Based** title and **Text Editor**
   subtitle. Click the blue version pill to copy the version number.
   Below it is the description: “A tabbed plain-text editor with document
   baseline comparison. Review changes without a repository.” The dialog also
   shows the release date (or **Unreleased build**), the copyright line and
   the no-warranty / MIT License notice.
- **Plain-text rendering.** Every file is shown as plain text. No language is
  attached to the editor or Diff Mode buffers, so Markdown headings, emphasis,
  code spans and list markers appear literally, and a `.rs`, `.md` or
  extensionless file is styled the same way. GtkSourceView provides line
  numbers, current-line highlighting and bracket matching. Find uses the
  buffer's normal selection colours. Theme schemes supply the text, selection,
  gutter, current-line and review colours.
- **Undo** (`Ctrl+Z`) and **Redo** (`Ctrl+Shift+Z` or `Ctrl+Y`) also appear in
  the editor context menu. Nearby typing and deletions in the same direction
  can share an undo step; cursor moves and pauses start a new step. Paste,
  Replace All, and other editor commands undo as a unit. Undo and Redo restore
  the cursor and selection, and a new edit after Undo drops the redo tail.
  Each tab keeps its own history when you switch tabs or save. Open tabs share
  a 64 MiB history budget; when it fills, older steps in less recently edited
  or undone tabs are dropped first. An edit group that cannot fit resets that
  tab's history. Closing the tab or reloading different text clears its
  history. Cursor and selection moves, including mouse clicks and **F12** /
  **Shift+F12** spelling navigation, keep **Undo** and **Redo** available.
  Based never writes editor undo history to disk.
- A document with unsaved changes shows a slightly raised `●` at 80% size
  followed by two spaces before its name in the title until it is saved or
  reverted.
  A read-only document shows a padlock icon in front of its name instead: at
  the start of its tab and at the front of the header-bar title (scratchpads
  keep their colour swatch at the start of their tab). (The window title
  seen outside the app keeps the textual **(Read-Only)** suffix.) For
  script output tabs the gear, play, and log icons take precedence over the
  padlock in both places; for
  file-backed documents, the home-shortened directory path (ending with a
  slash) is shown as a compact subtitle below the name in the header bar.
  Hovering the title shows the full path; the tooltip is hidden while the
  tab context menu is showing. Right-clicking the title opens the same tab
  header context menu for the active tab (with **Copy file name**, **Copy full
  path**, **Close other saved tabs**, **Open folder in sidebar**, and the
  overflow tab switcher when applicable); untitled documents have no tooltip
  and a sole untitled tab has no menu. Closing the menu with Esc, a click
  outside, or either copy action returns focus to the editor. Both copy actions
  briefly flash the copy button's checkmark and show no toast.
- Closing a window with unsaved text prompts to save, discard or cancel. For an
  untitled document the prompt's save action reads **Save As** and opens the file
  chooser. A new
  untitled document that is empty, including one that was typed into and then
  cleared out again, closes without a prompt. A saved file whose text again
  matches what is on disk (for example after undoing every edit) is not
  considered modified either.
- Based starts with a dark, low-glare theme. Choose Light or an installed user theme in
  **Manage App…**, **Appearance** tab; it applies immediately and is remembered. Editor and diff text (and their line numbers) are
  slightly larger than the rest of the interface and use JetBrains Mono when it is
  installed, falling back to the system monospace font (see Appearance settings).
- On window focus and before entering Diff Mode, a new modification timestamp
  triggers a comparison with the last saved text. If the bytes are identical,
  Based remembers the timestamp without prompting. Otherwise, it offers to
  reload or keep the in-memory draft.
  The focus check also works in Diff Mode. Reloading returns to the editor
  and discards unconfirmed review changes, without changing the saved baseline.
  The dialog requires **Reload from Disk** or **Keep Current Text**; Esc and
  other dismissal attempts do not close it. Keeping the current text leaves the
  review untouched and continues any pending action, but does not acknowledge
  the disk change, so the warning can return on the next check. Saving with
  **Ctrl+S** makes the same check and asks before overwriting a file whose
  contents changed on disk. If the file is missing or unavailable, **Could
  not save** leaves the draft intact; use **Save As** to save to a different
  path, leaving Diff Mode first if needed.
- Quit with **Ctrl+Q**. It goes through the normal window close flow: dirty
  tabs get their save prompt and tabs with accepted review changes are asked
  before those are discarded. Cancelling a prompt or failing to save a file
  leaves the window open with the unresolved draft. Tabs already closed
  during quit stay closed.

Files are read and written as UTF-8. CRLF, LF and mixed endings are preserved
exactly. Atomic saves and cross-device moves preserve permission bits where
supported; ownership, ACLs, extended attributes, file capabilities and hard
links are not preserved. Files containing a NUL byte are refused. Files above 1 MiB show a
warning at open and reload because diffing runs in-process. Files above 16 MiB
are refused at open and reload, and a buffer that grows above 16 MiB cannot be
saved until text is removed. Inserted line breaks, including Enter, are
normalized when the document has a uniform LF or CRLF style (LF for a document
with no breaks yet). Mixed endings do not trigger normalization.

## Review Changes

Press **F5** or click **Review Changes (F5)** in the header bar.
Diff Mode compares the baseline with the current editor text, so unsaved edits
can be reviewed without writing them first. The left pane is the live document
(read-only) and its header shows the document's path, shortened to `~/...` when
it is under your home folder; hovering a shortened or ellipsized path shows the
full path as a tooltip. The right pane is
the baseline and its header reads `Baseline`. Each header has a right-aligned
local timestamp in `YYYY-MM-DD HH:MM` form and a thin grey bottom border
matching the divider between the panes; scrolling does not paint shadow
gradients at its edges. The live side shows the last
in-memory edit, or the file's last-save time before any edit; its tooltip says
**Last edit** after an edit, or **Last saved** before one. The baseline side
shows the baseline's modification time, with the tooltip **Last saved**.
Accepts and undos in memory do not change the baseline timestamp.
The Confirm button shows how many
changes have been accepted since the last Confirm, for example `Confirm (3 changes)`.
Each whole-hunk accept or inline accept counts as one change; Accept All counts
the pending whole hunks as changes and remains one undo step.
Each individual accept adds exactly one; Undo
restores the previous count. The Confirm count is independent of the number
of pending hunks, which can change when re-diffing regroups them. A replacement
split around an unchanged blank line is shown as one hunk when both sides
contain changed text; otherwise blank-separated changes remain separate.
Each review keeps up to 64 MiB of undo data in memory, with no fixed step
count. Older steps are dropped as the budget fills; the newest step is always
kept.
For an untitled document the header button reads **Save As** and opens the
file chooser, while `F5` does nothing until the document has been saved once.

| Key | Action |
| --- | --- |
| `Up` / `Down` | Previous / next hunk in full diff (clearing any pane text selection), or individual change in inspection (no wrap) |
| `Right` | Accept the selected hunk or inline change in memory, re-diff, advance |
| `Left` | Undo the last accept in memory |
| `Enter` | Inspect the focused hunk or return to the full diff |
| `Esc` | Return to the full diff from inspection. In the full diff, leave Diff Mode, confirming first when changes have been accepted |

These are unmodified shortcuts. With Shift, Ctrl, Alt, Super or Meta held, they
do not navigate, accept, undo or change inspection. When the Folder Sidebar
file tree has focus, its usual keys take precedence: **Up**/**Down** move
between rows, **Left**/**Right** collapse or expand folders, and **Enter**
acts on the sidebar selection.

Accept All is available from the full Diff Mode toolbar. Accepting and undoing only
change the in-memory baseline; nothing is written to disk until **Confirm**.
When **Esc** would discard accepted changes, **Discard accepted changes?**
asks “Accepted changes aren't confirmed yet. Discard them and return to
editing?” with **Cancel** and **Discard and End Review**. It does not change
the live document or the saved baseline.
**Confirm** saves the live document first if it has unsaved edits, then writes
the accepted baseline in one go. Cancelling that save prompt keeps Diff Mode
open and the baseline untouched. **Create Baseline** also needs a saved
document.

The same actions are available as buttons in the full-width Diff Mode
toolbar. In the full
diff, the **Inspect** and **Accept** tooltips read **Inspect hunk (Enter)** and
**Accept hunk (Right)**. In inspection, **Accept** shows **Accept change (Right)**.
The leave button on the right reads **Close** in the full diff or **Back** in inspection
while no uncommitted changes have been accepted (**Close** uses blue
suggested-action styling when the two panes are identical), and
**Confirm (1 change)** or **Confirm (2 changes)**, and so on, once at least one has;
**Confirm** turns green when every hunk has
been accepted. **Confirm** commits the accepted baseline to disk. If differences
remain, it stays in Diff Mode, resets the accepted count to zero and clears
accept-Undo history while preserving the current hunk and scroll position.
Green **Confirm** commits and returns to the editor. **Close** leaves without
writing anything; **Back** returns from inspection to the full diff. In the full diff, **Esc** asks to discard accepted changes before returning to the
editor; with nothing accepted it returns immediately. **Left** is the undo key.
Closing the window asks the same before discarding uncommitted in-memory hunks,
without touching the last confirmed baseline; a dirty live document still gets
the usual save prompt first. Quit prompts for each affected tab.
New File and Open File remain available in Diff Mode. They work in other tabs
and leave the current review intact.

Line-level changes are highlighted as background tags and word-level changes
within changed lines get an additional highlight. Adjacent word differences
separated only by whitespace form one continuous highlight, like the review
unit that Accept applies; unchanged words and punctuation separate highlights. Normal hunks use dark amber,
with brighter amber for inline differences; selected hunks use dark red, with
brighter red for inline differences. Dark themes use white text; light themes
use black text on lighter amber/red backgrounds. Highlights are opaque, without
blending against the editor background. Blank lines inside a hunk show a faded,
display-only pilcrow (`¶`) on the word-level background, except for pure
insertions or deletions on blank lines, which show a strong-red caret at the
exact boundary instead; display-only markers are never copied or accepted. A
change in the final newline
also marks the display-only line after it on the side that changed; a pure
insertion or deletion at the end of the file does not mark the unchanged side.
In inspection, blank-line pilcrows use the focused-hunk background unless the
selected change covers them.
When the focused hunk is a pure
insertion or deletion, the empty pane marks the exact boundary with the same
3px strong-red bar used by inspection, so that pane still shows where the
change belongs; the bar scrolls with the text on both axes. In the full diff,
the focused hunk's line numbers use the stronger current-line colour (and bold
unless the theme explicitly sets `bold="false"`); the theme's `auto`/percentage
gutter opacity applies only to normal line numbers, so focused rows are not
dimmed twice. An empty side emphasises its boundary row.
Both panes scroll independently in both directions. Mouse wheel, scrollbar,
touchpad and Page Up/Page Down scrolling affect only the pane being used.
Moving to a hunk scrolls each pane to its own anchor and resets horizontal
scrolling to zero. The full diff leaves lines unwrapped, and the two panes are
always the same width.

Each pane has its own status bar showing `bytes`, `chars`, `lines`, the line-ending
style and `UTF-8` for that pane's text (live document on the left, in-memory
baseline on the right). The bars update after every accept and undo. The
cursor and insert-mode fields are omitted because the panes are read-only.

### Inspect a hunk

Focus a hunk, then press **Enter** or click **Inspect** just left of **Accept**.
Each pane shows only its side of that hunk, wraps long lines and scrolls
independently. Insertions and deletions leave one pane empty. Its header keeps
the same document path or `Baseline` label and timestamp in either view,
without an empty-side suffix. The pane statistics describe the excerpts.

Inspection reviews **individual changes within paired lines**, rather than
accepting the entire line. Pure inserted/deleted blocks remain atomic.
Changes separated only by whitespace (including matching line breaks and
indentation within a hunk) are reviewed as one phrase-level change;
an unchanged word or punctuation still separates them.
**Up** and **Down** (or the arrow buttons) select the
previous/next change, continuing into adjacent pending hunks when necessary.
Unchanged context has the normal editor background. The selected change is
highlighted with the stronger red inline background; other differences use the
selected-hunk red background. Both use white text in dark themes and black text
on lighter reds in light themes, without underlines. Review highlights change
colour only and add no bold formatting. Full Diff Mode
keeps its amber inline backgrounds. The whole hunk is not highlighted.
The **Accept** button or **Right** accepts only the selection. For example,
`quick → fast` and `jumps → sleeps` in one sentence can be accepted independently.

Replacements are atomic (not separate delete/insert accepts). Whitespace and
punctuation changes are reviewable too. Line-ending changes are separate.
A zero-width side is marked by a
strong-red caret at the exact insertion/deletion boundary; the adjacent text is
not itself replaced or styled. A wholly inserted or
deleted block is one atomic change: its
entire non-empty side uses the stronger focused-red background, and Right
accepts the whole block in one undo
step. Up/Down moves to another change, not between lines of that block. Unequal
multiline replacements — and unrelated equal-length multiline blocks that share
no meaningful unchanged text — remain atomic: Based does not guess which
lines should be paired.
Use full Diff Mode to accept a whole hunk at once.

After acceptance, inspection follows the next pending change by live-text
position when it lies in the hunk being inspected. Re-diff regrouping uses the
original hunk's live-text span, so a split or shrunk hunk still counts as one
region and keeps its accepted lines visible as unhighlighted context until the
region is drained or you navigate to another hunk. If the accepted change was the region's last pending change, inspection
advances to the next pending hunk; if there is none, it falls back to the last
remaining change. The excerpts scroll independently to keep the selected change
visible, including within long wrapped paragraphs. **Left** undoes the last accept and restores the exact
selection. **Esc** and **Enter**
return to the full diff at the selected hunk. With no uncommitted accepts, the
right-aligned button reads **Back**, with tooltip **Return to full view (Enter)**.
It returns without accepting, undoing or committing anything; there is no
separate Back button beside Accept. There is no information row below
the toolbar: keyboard hints, the In sync message and change descriptions are
omitted so the panes have more space. Short button tooltips show the controls.
Accepting the final change returns to the full, in-sync diff automatically.
Undo after that automatic exit restores a hunk selection in the full diff.
Switching back into an unchanged inspection remembers its inline selection.

Full diff and inspection use separate, persistent pane pairs. The full-document
buffers, layout and viewport stay intact during inspection, so returning to
the same hunk requires no text replacement or scroll restoration. Accept and
Undo update changed text and highlights in the retained full diff instead of
rebuilding both panes for each small edit, and whole-hunk Accept keeps unrelated
hunks stable instead of re-aligning distant repeated lines. Navigation positions
the panes at the newly selected hunk before switching back. There is no fade or
opacity mask.

The full and inspection panes use the same **Tab Width** as the editor.
Diff panes mark literal tabs so they can be distinguished from spaces.
The mark is display-only.

The right-aligned **Confirm** retains its save behavior. A partial Confirm
preserves inspection and the selected change, then becomes **Back**. After
returning to full diff it becomes **Close**.
The **Close** button has no tooltip; **Confirm** retains its concise save tooltip.
Use **Space** to activate a focused toolbar button.

### Create Baseline

The header button reflects the state of the open file:

- **Untitled document:** the button reads **Save As**, is enabled on a blue
  (suggested-action) background, and opens the Save As dialog. It has no
  tooltip. Once saved, the button becomes **Create Baseline**.
- **Saved file with no baseline yet:** the button reads **Create Baseline**.
  Clicking it writes the saved text to the baseline store
  and nothing else: you stay in the editor, and the button becomes **Review
  Changes (F5)**, disabled while the text matches the new baseline. A document
  with unsaved edits gets the usual Cancel / Save prompt
  first. `F5` only shows a short notice until a baseline exists.
- **Saved file with a baseline:** the button reads **Review Changes (F5)**. It
  is enabled while the editor text differs from the baseline and disabled when
  the two match or while Diff Mode is showing. Its `Compare with baseline`
  tooltip is hidden in Diff Mode. `F5` still flashes **No Changes** when there
  is nothing to review.

The button refreshes when a file is opened or saved, after a baseline is
created (including from the Folder Sidebar's **Create Baselines…** context
menu action), after the file is renamed, when the window regains focus, when
**Manage App…** closes, and when an edit settles and changes whether the
text matches the baseline.

If the baseline already equals the live text, Review Changes briefly shows
**No Changes** on the button and the view is not entered. An in-sync diff
(after accepting everything) stays on screen as two identical panes with the
navigation and accept buttons disabled.

## Behavior settings

Open **Manage App…** (just above **Run Script…** in the main menu) or press
**Ctrl+,**, then choose **Behavior**. Its settings use the same wide layout as
**Appearance**.
Changes apply immediately and are remembered.
**Restore Defaults** at the bottom resets and saves the Behavior settings
together. It is disabled when the settings are already at their defaults.
**Close** dismisses Manage App.

- **Remember session state** (on by default): after a completed quit, reopen
  files, scratchpads, and comparisons in tab order, restore each tab's **Read
  Only**, **Word Wrap**, and **Markdown Preview** state, and select the
  previously active tab if it is available. It also restores the Folder
  Sidebar's folder, whether it was open or collapsed, and its width. Files
  reopen from disk; inactive restored tabs (including Markdown previews and
  comparisons) defer loading their contents, rendering, and folder scans until
  you select them, and a collapsed Folder Sidebar defers listing its folder
  until you show it. Restoring comparisons does not modify recent comparison
  history. Untitled drafts, undo history, Diff Mode state, expanded sidebar
  branches, and sidebar selection are not restored. Unavailable or invalid
  items are skipped and counted in the session-restore warning; if an inactive
  restored tab later fails to open when selected, Based reports the error and
  removes that tab. If no saved tab can be reopened, Based starts with a fresh
  Untitled tab. A file or `--compare` pair opened from the command line or file
  manager takes focus when it opens (leaving the saved active tab unloaded until
  selected), and a folder opened from the command line or file manager takes
  precedence over the remembered folder.
- **Remember recent files and folders** (on by default): list recently opened
  files and folders in menus and dialogs. Turning it off immediately clears the
  stored recent-file and recent-folder lists, hides them everywhere, and stops
  recording new entries; turning it back on resumes recording from an empty
  list. If the stored lists cannot be removed, a warning toast reports the
  cleanup failure.
- **Sort tabs alphabetically** (**Tabs** section, off by default): keep open
  tabs sorted in alphabetical order and disable manual tab reordering (both
  dragging and keyboard reorder shortcuts). Open scratchpads stay grouped at
  the start in fixed color order (Red, Amber, Green, Blue, Violet), named tabs
  are sorted case-insensitively by display name (ignoring unsaved/review
  markers, tie-breaking same-named files by path), and plain **Untitled** tabs
  stay at the end.
- **Auto Indentation** (on by default): **Enter** copies the previous line's
  indentation into the new line. Turn it off to insert only a line break.
- **Indentation Character** (**Space** by default): sets whether the Tab key
  inserts spaces or one literal tab.
- **Spaces per Indent** (2 by default, range 1–32): sets how many spaces a
  Tab keypress inserts in Space mode and the step for space-indented lines.
- **Tab Width** (2 by default, range 1–32): sets the columns between tab stops
  in the editor and both Diff Mode views. It affects display only.
- **Spell Check Language** (**Off** by default): choose **Off** or an installed
  system dictionary language to enable the editor context menu's **Spelling**
  submenu (see **Spelling suggestions** above). Languages come from installed
  hunspell/aspell dictionary packages, and the dropdown keeps its initial width
  and height while open so it never jumps during filtering; its plain
  **Filter** field narrows the list by case-insensitive substring as you type,
  showing **No matching languages** at the top when nothing matches. **Up** and
  **Down** move between **Filter** and the results list, **PgUp**/**PgDn**
  move focus by a page of rows, **Home** jumps to the first row (and then
  **Filter** when pressed again), **End** from the end of **Filter** jumps to
  the last row, and **Esc** clears the filter first before closing the
  dropdown. If the chosen language descriptor
  is ellipsized in the row, hovering over the selected value shows the full
  name as a tooltip. Changes apply immediately; a saved
  language whose dictionary is no longer installed behaves as **Off** rather
  than substituting another language. **Restore Defaults** resets it to
  **Off**.
- **Personal Dictionary** (**Edit** button, disabled when **Spell Check
  Language** is **Off**, or **Ctrl+F12** anywhere in the window): closes
  **Manage App…** and opens the active
  language's Enchant personal dictionary file
  (`$XDG_CONFIG_HOME/enchant/<lang>.dic`, or `~/.config/enchant/<lang>.dic`)
  in a normal tab, creating an empty file if none exists yet. Pressing
  **Ctrl+F12** while **Spell Check Language** is **Off** shows a **Spell Check
  Language is Off** warning toast. Saving the file
  reloads the spell-check dictionary immediately so edits and removals take
  effect without restarting Based.
- **Scratchpad autosave**: choose **After 1 second**, **After 5 seconds**
  (default), **After 60 seconds**, or **On close or quit**. The delay runs
  after the last edit. **Ctrl+S**, closing the scratchpad, and quitting always
  save pending edits.

Cancelling quit leaves the previous session record in place.

## Appearance settings

Open **Manage App…** from the menu or with **Ctrl+,**. It opens on **Appearance**
the first time it is opened in a session and remembers the last selected tab
when reopened, with **Fonts**, **Editor**, and **Themes** sections.
Keyboard navigation starts on the active tab header: **Left** and **Right**
switch tabs with wraparound (and **Ctrl+Tab**/**Ctrl+Shift+Tab** or
**Ctrl+PageUp**/**Ctrl+PageDown** switch tabs from anywhere in the dialog),
**Down** or **Tab** enters the tab's controls, **Up** and **Down** move row by
row across sections, spin fields, and the footer (falling through to the next
control on the bottom row before wrapping to the active tab header, and
wrapping from the active tab header to the bottom control on **Up**; spin
fields restrict input to digits and step by ±1 on **+**/**-**), **Left** and
**Right** cycle between side-by-side controls on the same row,
**Tab**/**Shift+Tab** step through every control in order, and
**Ctrl+Up**/**Ctrl+Down** scroll the active page vertically.
Theme and **Highlight current line** changes apply immediately. Font fields are drafts until **Apply** (shown in the **Fonts** header whenever the fields differ from the current font) is
clicked or Enter is pressed in either field; closing the dialog discards
unapplied font edits.

The **...** button attached to the right of the **Font family** field, forming
a split-control-like group, opens a searchable popover of installed font
families that can be stored there. Each family name stays in the interface font
with the 12 pt preview `The quick brown fox jumps over the lazy dog` underneath
in that family, so symbol or dingbat fonts only affect the preview line. The first
installed family already in the field is highlighted; otherwise the first match
is highlighted. Search matches family names case-insensitively by
whitespace-separated substrings; **No matching fonts** appears when nothing
matches. **Up**/**Down** from the search field move to the first/last result,
**Enter** chooses the highlighted result, and **Escape** or clicking outside
closes the popover without changing the draft. Choosing a family moves it to
the front of the comma-separated list, keeping every other fallback in order
and removing any existing occurrence of the chosen family regardless of case.
If it is already first, the field is left untouched. The button changes only
the family draft, leaves **Font size (pt)** alone, and does not apply or save
anything itself. Applied settings affect
all existing and future editor/diff views and their line numbers, leaving the
interface font alone. Each newly opened dialog starts from the current settings;
applying font fields replaces both font settings globally.

### Editor

- **Highlight current line** (off by default): shades the background of the
  cursor’s current line in the editor. It affects only the line background
  shading; the current line number in the gutter remains highlighted either way.

### Themes

The **Appearance** tab of **Manage App…** lists **Based Dark** (default),
**Based Light**, then installed user themes, each with a small gutter-and-text
sample. Click a row to change every open window immediately. The selected ID is
saved in `$XDG_DATA_HOME/based/theme` (normally
`~/.local/share/based/theme`).

#### User themes

Each immediate subdirectory of `$XDG_DATA_HOME/based/themes` is one bundle:

```
cola-n-cream/
  theme.conf
  scheme.xml
```

`theme.conf` is UTF-8, with four required keys, each appearing exactly once:

```ini
id = cola-n-cream
name = Cola & Cream
description = Warm cream theme with cola-brown text and caramel accents
mode = dark
```

Blank lines and whole-line `#` comments are allowed. Values are unquoted text;
unknown or repeated keys, empty values and control characters are errors.
`mode` is exactly `dark` or `light`. IDs start with an ASCII lowercase letter,
contain only lowercase letters, digits and hyphens, and have at most 64 bytes.
`dark`, `light` and the `based-` prefix are reserved. Names/descriptions display
as plain text. No palette values belong in the descriptor.

`scheme.xml` is a normal GtkSourceView 5 style scheme whose ID must be
`user-<descriptor-id>` (for this example, `user-cola-n-cream`). It supplies the
editor text, selection, cursor, current-line, gutter, bracket and review
colours. Based renders documents as plain text, so syntax (`def:*` or
language-prefixed) styles are not needed. Default GtkSourceView search paths
remain available for parent schemes. Bundles cannot depend on other Based
user bundles; each is loaded by its own manager. A bundle without a line-number
sentinel loads its exact `scheme.xml`; when a sentinel is present, Based
writes a sanitized copy to `$XDG_DATA_HOME/based/styles/<scheme-id>.xml`
and loads that copy. The bundle's `scheme.xml` remains the source of truth.

The Cola & Cream example deliberately pairs `mode = dark` (dark application
chrome) with a light cream editor and explicit light review colours. `mode`
selects the libadwaita chrome and the fallback review palette; it does not
constrain the scheme's own colours.

The `line-numbers` foreground is optional. It may be omitted, blank, `auto`, or a
percentage such as `70%`:

```xml
<style name="line-numbers" foreground="70%" background="gutter-bg"/>
```

`auto`, a missing value and a blank value mean 50% opacity. Based derives the
normal gutter colour from the `current-line-number` foreground at that opacity.
These sentinels are Based extensions, not GtkSourceView colours; Based
sanitizes them before loading the scheme. An explicit `line-numbers` colour
always wins, and a parent scheme's explicit colour counts as defined unless the
theme uses a sentinel. Invalid percentages fall back to `auto`.

`current-line-number` is bold by default, matching the editor's cursor line;
set `bold="false"` to disable it. The `auto`/percentage `line-numbers` opacity
affects normal line numbers only; focused Diff Mode numbers use the full
`current-line-number` colour.

The project includes four example bundles: **Cola & Cream**, **Forest Dusk**,
**Grape Bubblegum** and **Slate Haze**. `./install.sh` copies any missing
example themes into `$XDG_DATA_HOME/based/themes/` automatically (without
overwriting existing directories). To copy or restore them manually from the
project root:

```bash
themes="${XDG_DATA_HOME:-$HOME/.local/share}/based/themes"
for theme in cola-n-cream forest-dusk grape-bubblegum slate-haze; do
  mkdir -p "$themes/$theme"
  cp "examples/themes/$theme/theme.conf" "examples/themes/$theme/scheme.xml" "$themes/$theme/"
done
```

**Restart Based after installing, editing or removing bundles.** The catalog,
loaded schemes and palettes are retained for the process lifetime; there is no
live file monitor, Reload button or in-app installer. The Appearance picker and
theme cycling use the same order: Dark, Light, then bundle directory names sorted case-sensitively
by OS filename ordering. Symlink directories, symlinked `scheme.xml` files, `scheme.xml` files over 1 MiB
and loose files are ignored. For
repeated descriptor IDs, the first loadable bundle wins; invalid earlier bundles
do not reserve an ID. Invalid descriptors, missing/mismatched/unloadable XML,
unresolved parents, duplicates and unavailable saved choices appear in Appearance
and on standard error. A missing themes directory is normal. An unavailable saved
ID selects Dark without overwriting the saved preference until another selection.

Review highlights use four dedicated XML styles, with two standard palettes.
The built-in **Based Dark** and **Based Light** schemes include these styles
as a reference; user bundles may omit any or all of them and inherit the standard
palette for their declared mode. Dark-mode themes use white foreground
(`#ffffff`); light-mode themes use black foreground (`#000000`):

| XML style | Dark background | Light background |
| --- | --- | --- |
| `based:hunk` | `#664400` | `#fff0c2` |
| `based:word` | `#8a5a00` | `#ffd477` |
| `based:focused-hunk` | `#702020` | `#fad6d6` |
| `based:focused-word` | `#ad3030` | `#f39a9a` |

For example, add this inside a bundle's `scheme.xml` to override a review style:

```xml
<style name="based:hunk" foreground="#ffffff" background="#664400"/>
```

The active tab uses a separate `based:accent` colour. The standard accents
are `#e0b36b` for dark themes and `#b36605` for light themes; the built-in
schemes show them as examples. User bundles may omit the style to use the
mode-standard accent, or override it:

```xml
<style name="based:accent" foreground="#e0b36b"/>
```

Both full diff and inspection use these exact, opaque foreground/background
pairs. They are never mixed with the editor background, selection colours or
other highlight layers. The foreground supplies the text colour inside review
highlights. Effective parent/use-style inheritance is supported. Missing styles
use the standards for the theme's declared dark/light mode, not its measured
editor background. Explicit XML overrides take precedence in either mode. Unset,
invalid or translucent fields use the matching mode-standard field.
A pair below 4.5:1 contrast falls back to its complete mode-standard
pair with a diagnostic, rather than changing its blend strength. Restart after
editing XML, as for other theme changes.

Theme previews show the gutter and a non-selected sample line. The gutter uses
the scheme's normal `line-numbers` colour, including its dimness; the sample text
uses the `text` colour with a readability fallback. The active-tab
tint mixes `based:accent` with the header background at 35%. Normal editor
text is preserved, so an arbitrary user scheme can still contain poor colour
combinations (low base-text contrast is diagnosed). No automatic guarantee is
made for every theme style or the libadwaita header across all system settings.

### Fonts

The font family is a comma-separated list of unquoted names (for example
`Fira Code, monospace`); the first installed family is used. Names accept letters,
numbers, spaces, hyphens and underscores, must start with a letter or underscore,
and must not be empty. The list is limited to 256 UTF-8 bytes. Font size is a whole
number from 6 to 48 pt. Defaults are `JetBrains Mono, Monospace` and 12 pt.

**Restore Defaults** at the bottom left immediately restores **Based Dark**,
**Highlight current line**, and the default font family and size for all windows, and remembers all settings.
It also resets this dialog's font fields, discarding unapplied edits; font drafts
in other open Appearance dialogs are left alone. The button is disabled when
the applied theme, **Highlight current line**, font, and this dialog’s font fields are already at their
defaults. There is no confirmation, and
installed user themes are not removed. If a setting cannot be saved, it still
applies for this session and a warning is shown.

The app writes `$XDG_DATA_HOME/based/appearance` (normally
`~/.local/share/based/appearance`):

```
font_family = Fira Code, monospace
font_size_pt = 14
highlight_current_line = false
```

Missing, unreadable or oversized state uses defaults; malformed values are ignored
per field.
If saving fails, the font still applies for this session and a warning is shown.
Theme selection remains in the separate `theme` state file. Per-window zoom is
future work; the font size here is an application-wide preference.

## Baseline storage

Baselines live under:

```
$XDG_DATA_HOME/based/baselines/
# normally ~/.local/share/based/baselines/
```

The store mirrors the canonical absolute path of each document. For example:

```
~/.local/share/based/baselines/home/you/notes/todo.md
```

Each baseline is an exact byte-for-byte copy of the text, with no metadata or
header, and uses the same 16 MiB cap as documents. Symlinks are resolved, so a
link and its target share one baseline.
No baseline or other persistent artifact is written next to user documents.
Baseline writes and live-file saves use a short-lived hidden temporary file and
a rename. A failure while writing the temporary file leaves the original file
untouched. Only live-file saves can fall back to direct writes if a shared
mount rejects the rename. New baseline files and directories are private to the
current user. The store root is secured when Based next writes a baseline;
if you have an existing store, make sure its root is accessible only to your
user rather than waiting for another write. Also check any backups or copies
of the store.

The **Baselines** tab in **Manage App…** (menu or **Ctrl+,**) walks the
store in the background the first time it is shown (if a scan takes more than a
moment, a spinner and **Scanning baselines…** appear meanwhile; the rest of the
dialog stays responsive, and the result is reused until a create, link or
delete rescans) and lists:

- baselines whose live file no longer exists (orphans), with a checkbox and
  last-modified date;
- baselines whose live path is under an unavailable volume mount (for example
  an unshared `/mnt/chromeos/...` folder). A missing folder below a mounted
  volume is treated as an orphan instead.

Only checked baselines that are currently listed (the current document's
baseline, if present, and any visible checked orphans) can be deleted, and
deletion always requires confirmation. Deleting a baseline discards only the
baseline; live files are never touched. While Diff Mode is active on the
current document, its checkbox is disabled with the tooltip `Leave Diff Mode to
delete this baseline`.

When orphaned baselines exist, the **Orphaned baselines** heading line shows
the caption **Renaming or moving files outside of Based may create orphans**
right-aligned,
and a row beneath it contains **Select All** (which toggles to **Deselect All**
once every visible orphan is checked), followed by a split-control-like group
with **Folder** as its left segment and the **Filter orphan paths** text field
attached on the right. **Folder** opens
the **Filter by Folder** dialog, which browses the virtual folder hierarchy
derived from the orphans' former file paths (even if those folders no longer
exist on disk), merging single-child chains and showing recursive orphan
counts. Choosing a folder limits the orphan list to baselines under it,
highlights the button, and relabels it with the chosen virtual path, using
middle ellipsis for long paths and showing the full path as a tooltip only
while it is ellipsized; the heading updates (for example, **Orphaned baselines
(301 of 412)**). Selecting **All Folders** restores the **Folder** label and
clears the folder restriction. After the dialog closes with a choice accepted,
keyboard focus moves to the **Filter orphan paths** field.

The **Filter orphan paths** text field filters the orphan list live by
case-insensitive substring of the full path (including the file name). The folder scope and path
text apply together, and the heading shows the visible count whenever either
filter is active. When the filters match no orphans, a dim placeholder reads
**No orphaned baselines match the current filters.** and **Select All** is
disabled when no orphan is visible. After deleting orphans, the folder filter
stays on the chosen folder while orphans remain there, or moves up to the
nearest ancestor folder that still has orphans (or back to all folders); the
path text stays until cleared or no orphans remain.

While focus is within the orphan cleanup region — **Select All**, **Folder**,
or an orphan row or checkbox — **Ctrl+A** selects every currently visible
orphaned baseline (never the current document's baseline) and **Ctrl+Shift+A**
deselects them. In the **Filter orphan paths** field and other text inputs,
these keys keep their normal text-selection behavior; from the tab header,
footer actions, **Current document** controls and copy section they are not
intercepted.

### Re-linking baselines

If a file is renamed or moved outside Based, its baseline is left behind as
an orphan and the file shows **Create Baseline**. Open the file, then open
**Manage App… → Baselines**: a **Current document** section at the top shows
the current document, whether it has a baseline (with a checkbox to delete it
when not in Diff Mode, a square **+** **Create Baseline** button when it has no
baseline — disabled with the tooltip `Save the document before creating a baseline`
for unsaved or untitled documents — or the tab's color swatch and *"Scratchpads
cannot have baselines."* for a scratchpad), and whether linking is available.
Linking is not available for an untitled document, a scratchpad, or a document
that already has a baseline (linking never replaces one). Path tooltips in the
Baselines tab only appear when a path is truncated with ellipses, paths are
highlighted on hover, and clicking a path copies the full path to the clipboard.

- **Link** (on each orphan row) *moves* the orphan's baseline to the current
  document. The old entry disappears.
- **Copy a baseline from another file** (a collapsed section, with a path
  filter) lists baselines whose file still exists. **Copy** gives the current
  document its own copy of that baseline and leaves the original alone. This is
  useful after Save As, when you want to compare the new file against the old
  file's last baseline.

Both lists show the best matches first: same file name, then content similarity
to the current editor text, then most recently modified, with badges such as
"Same file name" and "87% similar" (similarity of 80% or more is shown in
green). Link and Copy act immediately, without a
confirmation dialog; neither replaces an existing baseline. Live files are never
modified, and unsaved edits do not need to be
saved first. Renaming or moving with **Rename or Move** needs none of this,
because the baseline moves with the file, and Save As can copy the baseline
for you.

## Run Script

Press **F9** or choose **Run Script…** in the main menu to open the **Run
Script** dialog. **Run Script…** remains available while Diff Mode is open.

**Open Terminal** (`Ctrl+T`) is just below **Run Script…** in the main menu.
It opens the terminal in the Folder Sidebar's current folder, or, if no
sidebar folder is set, in the active file's folder or your home folder.
Based uses `$TERMINAL`, `x-terminal-emulator`, or another installed Linux terminal.
On ChromeOS, Based passes the folder to the host Terminal explicitly.

**Compare…** (`Ctrl+Alt+C`) sits below **Open Terminal** in the main menu and
opens the **Compare** dialog for picking two files or two folders to compare.
You can also launch a comparison directly from the command line with
`based --compare <A> <B>` (two files open a Compare Files tab; two folders open
a Folder Compare tab; an already-open pair `{A, B}` in either order focuses the
existing tab, including a dormant restored session tab). Relative arguments for
both `--compare` and ordinary positional paths resolve against the invoking
process's working directory, including when forwarded to an already-running
Based window. Opening a pair via `--compare` records it in recent comparisons
while **Remember recent files and folders** is enabled. Invalid invocations
print an error to the caller's `stderr` and exit non-zero without creating a
window or tab: wrong argument count (`based: --compare requires exactly two
paths` / `Usage: based --compare <A> <B>`), empty path (`based: path argument
cannot be empty`), missing working directory for a relative path (`based:
cannot resolve relative path '<path>': working directory is unavailable`),
unreadable or missing path (`based: cannot open '<path>': <reason>`), mixed
file and folder (`based: both paths must be files or both must be folders`),
unsupported entry type (`based: '<path>' is neither a regular file nor a
folder`), identical canonical paths (`based: cannot compare a file with
itself` / `based: cannot compare a folder with itself`), or `--wait` without
any file or `--compare` target (`based: --wait requires at least one file or
--compare <A> <B>`). Pass `--wait` (`-w`) alongside `--compare <A> <B>` or one
or more positional files to keep a forwarded command waiting until every opened
tab closes (including closing the sole remaining tab in place) or Based exits,
without blocking the GUI; on a cold start, the CLI process is the GUI process
and exits when Based closes. If `--wait` or `--compare` fails to open its
target (for example a missing, oversized, or non-UTF-8 file), the command
exits non-zero instead of waiting. For `git difftool` (including `--dir-diff`),
use `git difftool --no-prompt --extcmd='based --wait --compare'`; for
command-line editors such as `git commit`, use `EDITOR="based --wait"`.
Switch explicitly between **Folders** and **Files** in the header bar
(defaulting to **Folders** when the window starts), enter
absolute paths or click the linked browse button (folder icon in **Folders**
mode, document icon in **Files** mode), click **⇄** to swap the two fields,
and click **Compare** on the same row. Invalid or matching fields are outlined
in red while unfocused (the blue focus outline takes precedence while editing).
When appropriate, the **Compare** dialog pre-populates from the current
context: pressing **Ctrl+Alt+C** while keyboard focus is on a non-Trash file
or folder row in the Folder Sidebar switches to **Files** or **Folders** mode
and populates the left field (or both fields when two items of the same kind
are checked in checkmark mode); pressing it on the sidebar's root folder
button uses **Folders** mode with that folder. Outside the sidebar, it keeps
the active session mode and pre-populates the left field with the active file
(in **Files** mode) or the open Explorer folder (in **Folders** mode). Initial
keyboard focus lands on **Right** when **Left** is pre-populated, on
**Compare** when both sides are pre-populated and valid, or on **Left**
otherwise. Each path field's context menu also offers **Set to Current
Folder** (in **Folders** mode) or **Set to Current File** (in **Files** mode)
when an Explorer folder or active file is available, disabled if the field
already matches it. Below the
picker row, recent comparisons are shown in two columns — **Folders** on the
left and **Files** on the right (up to five rows each) — when **Remember recent
files and folders** is enabled in **Manage App → Behavior** (missing or
wrong-kind entries are pruned lazily when the dialog opens, and turning the
setting off clears the list). Left-click, **Enter**, or **Space** on a recent
row opens that comparison immediately; right-click, **Alt+Enter**, **Alt+Space**,
or **Menu** / **Shift+F10** switches the mode and populates both fields without
closing the dialog. Use the row's remove button or press **Delete** on a focused
row to forget an entry (focus moves to the next remaining row, or back to the
left field if both columns are empty). Arrow keys navigate across the header
mode toggle (**Left**/**Right**, **Down** to the picker row), the picker row
(**Up** to the mode toggle, **Down** to the recent lists, **Left**/**Right**
between sensitive controls and out of entries at start/end of text with no
selection), and the two recent columns (**Up**/**Down** within a column,
**Up** from the top row back to the picker row, and **Left**/**Right** between
**Folders** and **Files**).

For the complete authoring specification (all field types, CLI/environment
parameter passing, sandboxing details and language examples), see
[Writing Scripts](scripts.md) or click the document icon (**Open the script
authoring guide**) in the Run Script dialog header. The guide opens as a
strictly read-only reference tab (see **User Guide** above).

Keyboard navigation in the Run Script dialog follows the same conventions as
Manage App: **Ctrl+Tab**/**Ctrl+Shift+Tab** and
**Ctrl+PageUp**/**Ctrl+PageDown** switch scripts in the sidebar with
wraparound, **Ctrl+Up**/**Ctrl+Down** scroll the active pane vertically,
**Tab**/**Shift+Tab** step through controls in order, **Up** and **Down** move
row by row across form fields and the footer (falling through across footer
controls and wrapping between the top and bottom of the form), and **Left**
and **Right** cycle within multi-control rows (including `file`/`dir` rows,
`paths` rows and action bars, and the footer).

### Discovering and choosing scripts

Based scans `$XDG_DATA_HOME/based/scripts/` (normally
`~/.local/share/based/scripts/`) each time the dialog opens, so newly added
or edited scripts appear immediately without restarting. Click **Browse…** in
the dialog header to pick a script elsewhere on disk. A red square beside the
filename marks a non-executable script; a yellow dot marks an executable
script that isn't installed. Hover over the marker to see the script's status.
Non-executable scripts also show a warning in the right-hand pane. A yellow
warning icon with the tooltip **Header error** marks a script whose metadata
header is invalid; selecting it shows the error in the right-hand pane.
A thick red ring with the tooltip **Missing dependency** marks a script
that requires a file Based can't read or find. The right-hand pane names the
missing files in red and disables **Run**. Pinned presets are also blocked.
Click a filename pill to copy the name, or hover over it for placement
instructions. Clicking the `chmod +x` pill makes
the script executable without running it, just like **Make executable**.
After restoring the files beside the script, reselect it or reopen Run Script.

Right-click a script in the list to select it and open its context menu.
**Open in editor** opens the script file in a tab behind the dialog (or
focuses its existing tab). **Install script**
copies a script from outside the Based scripts folder, makes the copy executable,
selects it, and moves any saved presets, active preset, parameter draft, and
status-bar pins from the browsed path to the installed path (merging with any
leftover presets at the destination, with incoming presets taking precedence on
name collisions). Dependencies must be copied separately. If the filename is
already taken, Based asks for a different
name. **Reinstall script** appears for an installed script whose filename
matches a bundled script and whose contents differ from the bundled copy; after
confirmation, it atomically replaces the file with the bundled version.
**Reinstall presets** appears for an installed bundled script whenever any of
its bundled presets is missing or differs from the bundled copy; it installs
missing bundled presets immediately and asks for confirmation before overwriting
each modified bundled preset (preserving any pinned state and ensuring
`$XDG_DATA_HOME/based/docs/scripts.md` exists when referenced). **Make
executable** appears for non-executable scripts and changes the selected file's
permissions without running it.

When one or more bundled scripts are missing from the Based scripts folder, an
**Install** menu button appears beside **Browse…** in the header bar listing
each missing bundled script (plus **Install all missing** when multiple scripts
are missing). Installing a bundled script also seeds any missing bundled presets
for that script without overwriting existing presets of the same name.

The last-selected script, each script's parameter drafts, any overridden
sandbox mode, and the chosen writable folder are saved automatically when
you switch scripts, close the dialog, or click **Run**. They are kept in
`$XDG_DATA_HOME/based/script-state` (normally
`~/.local/share/based/script-state`) and restored across restarts. Click
**Presets** beside a script's title (which updates to the loaded preset's name,
prefixed with `• ` when modified) to save updates to the active preset or save
under a new name (the name field is pre-filled with the loaded preset and
selected for quick editing), load a saved preset, pin or unpin a preset via the
pin icon beside it, delete a preset by activating its trashcan icon twice (the
first activation turns the icon red to arm it; activating it again deletes the
preset, and closing the popover or arming another row disarms it), or choose
**Reset to Defaults**. Press `Ctrl+S` in the dialog to save changes to the
currently loaded preset, or open the **Presets** popover to save under a new
name when no preset is loaded. **No Sandbox** still asks for confirmation
before every run even when remembered or loaded from a preset.

Click the script path shown below the title in the right-hand pane to copy the
full path to the clipboard (showing a **Copied full path** toast).

When one or more saved presets belong to script files that no longer exist on
disk, a status bar appears at the bottom of the left sidebar showing a yellow
sad-face icon and `× <n>` (with tooltip **Orphaned presets**). Clicking it
opens an **Orphaned presets** popover listing the orphaned preset names (duplicate names show their
associated script filename as a tooltip); choosing one closes the popover and
shows a read-only summary of its saved values in the right-hand pane alongside
a pencil button (to rename it), a chain-link button (to link the preset to an
existing script), and a two-click armed trashcan button (to delete it).

The sidebar row context menu offers **Delete script** (moving the file to
Trash). If the script has saved presets, it instead offers **Delete script
only** (keeping saved presets and pins so they become available again when the
script is restored to the same path) and **Delete script and presets**
(permanently removing its saved presets and pins as well). Each delete action
requires two clicks: the first click keeps the menu open and turns the item red
to arm it (clicking the other delete item disarms the first, and closing the
menu disarms it); clicking the armed item again performs the deletion.

When at least one script preset is pinned (or while any pinned, streaming, or
background script is running, or unviewed `stderr` is pending), a clickable
gear icon (**Run script**) appears in the editor status bar (to the right of
the whitespace indicator), swapping to an animated spinner while a script is
running and turning yellow while unviewed `stderr` is waiting.
Right-clicking it opens the **Run Script** dialog, just like `F9`.
Left-clicking it opens a **RUN SCRIPT** popover listing any transient
**View stderr** rows (click a row to open its live or finished `stderr` output
tab, or click its close button, right-click it, or press **Delete** while it is
focused to dismiss it) followed by pinned (and active)
script presets with a live **Filter** input at the bottom (**Up**/**Down** wrap
across rows, **Left**/**Right** step through items while preserving caret
movement inside **Filter**, **Home**/**End** jump to the first/last row outside
**Filter**, **Enter** activates the first match from **Filter**, and **Esc**
clears/dismisses). Left-clicking an idle
preset row closes the popover and runs it immediately; clicking a running row
stops it. If a running script finishes on its own while the popover is still
open, its row stays visually unchanged and clicking it simply closes the
popover without starting a new run. Whenever live script or pending `stderr`
state diverges from what the open popover is showing, a refresh icon appears
in the **RUN SCRIPT** header; clicking it (or pressing **F5**) rebuilds the
popover in place (preserving any filter text). Right-clicking any preset row opens that
script preset in **Run Script**.

### Bundled scripts

The repository includes these example scripts under `examples/scripts/`:

- `prompt-packer.py` — packs selected files and project folders into a single
  Markdown prompt, with optional prompt text, exclude globs and size limits.
- `coding-project-report.py` — prepares a Markdown prompt for a project review.
  By default, **Add project files as inline attachments** is unchecked, hiding
  **Files and Folders** and **Source Options** and generating an agentic
  workspace prompt (instructing the agent to inspect the repository directly
  without modifying files or running destructive commands) without invoking
  Prompt Packer. Checking it reveals **Files and Folders** and **Source
  Options** and packs your selected files via Prompt Packer for classic LLM chat
  sessions. Choose one or more focuses (**Correctness**, **Security**,
  **Performance**, **UI/UX**, **Restructuring**, **Documentation**, and
  **Features**), a **Change Latitude** from **Strict Backwards
  Compatibility** to **Radical Redesign**, and a **Review Depth** (**Concise
  Triage**, **Standard Review**, or **Deep Audit**). Choosing **Breaking Changes
  with a Migration Path** or **Radical Redesign** reveals an option to flag
  legacy compatibility code and obsolete references for removal. Add
  project constraints if relevant. **Product Goals**
  appears when **Features** is checked, and non-blocking warnings nudge you
  to add product goals or redesign constraints when left blank. Prompt Packer
  must be in the same folder; the bundled installer installs both. The script
  opens the prompt in Based without contacting a model.
- `create-archive.sh` — Bash + `tar` archive builder creating `.tar.gz`,
  `.tar.xz`, or `.tar` archives of selected files and folders inside a chosen
  writable directory, with optional `strftime` / `{sec}` timestamping, glob
  exclusions, and the executed `tar` command recorded in the Markdown report.
- `shell-command.sh` — runs a shell command entered in its monospace **Command**
  field, with an optional **Working Directory** (defaulting to the active
  folder) and an **Output** selector (**Mixed**, **Stdout**, or **Stderr**,
  defaulting to **Mixed**). Save each
  command worth reusing as a preset (the preset remembers its command, working
  directory, output mode, and sandbox settings).

`./install.sh` copies any missing example scripts into
`$XDG_DATA_HOME/based/scripts/` automatically (without overwriting existing
files), installs `docs/scripts.md` into `$XDG_DATA_HOME/based/docs/`, and
seeds any missing example presets for `prompt-packer.py` (**Create a Based
Script!** and **Greenfield Project Development**) into `script-state` without
overwriting existing presets of the same name. To copy or restore the example
scripts manually from the project root:

```bash
scripts="${XDG_DATA_HOME:-$HOME/.local/share}/based/scripts"
mkdir -p "$scripts"
install -m 755 examples/scripts/*.sh examples/scripts/*.py "$scripts/"
```

### Script metadata comment block

A script may include a metadata block near the top (within the first 64 KiB)
delimited by `--- based-script ---` and `--- end-based-script ---` inside
`#`, `//` or `--` comments. Scripts without a block still run with no input
fields.

```python
#!/usr/bin/env python3
# --- based-script ---
# name = LLM Prompt Packer
# description = Pack files and project folders into a single Markdown prompt.
# sandbox = read-only
# output_ext = md
#
# [field.paths]
# label = Files and Folders
# type = paths
# required = true
# positional = true
# help = Select one or more files or folders to include
#
# [field.verbose]
# label = Verbose details on stderr
# type = bool
# arg = --verbose
# default = false
# --- end-based-script ---
```

Top-level header keys: `name`, `description`, `sandbox` (`read-only`,
`writable-dir` or `none`; default `read-only`), `output` (`mixed`, `stdout`,
`stderr`; default `mixed`), `output_field` (optional
`choice` field ID whose value overrides `output` per run/preset), `output_ext`
(optional **Save As** extension), and `form_version` (default `1`).

Script authors can [group fields, define stable slider values, and add form
rules](scripts.md#sections-labeled-options-and-validation). Rules update the
form immediately, without starting the script. Errors block Run and pinned
launches; warnings are advisory. Hidden and disabled fields keep their draft
values but are omitted from the run; sections whose fields are all hidden (with
no visible section diagnostic) hide automatically.
Section headings and labels above controls have extra spacing to make the form
easier to scan. Labels directly below a separator use the regular spacing.

Each `[field.<id>]` section defines one input widget in declaration order:

- `type` (required): `text`, `multiline` (**Up**/**Down** on the first or last
  visual line moves focus to adjacent form fields), `int` (digits only, plus
  leading `-` when `min < 0`; **+**/**-** steps by 1 when `min >= 0`;
  **Up**/**Down** moves focus to adjacent fields), `bool`, `choice`, `slider`
  (stepped scale with its current value displayed below the track; **Left**/**Right**
  adjusts the value while **Up**/**Down** moves focus to adjacent form fields), `file`,
  `dir`, `paths` (multi-path
  picker with a path entry — press **Enter** to add an existing file or folder,
  expanding `~` and resolving relative paths from the current document's folder,
  open Folder Sidebar root, or home; trying to add a path already in the list
  flashes that row green; double-click any listed row, press **Enter** or **F2**
  on a focused row, or right-click → **Edit** to edit it in place; press
  **Delete** or **BackSpace** on a focused row to remove it, **Space** to flip
  Include ↔ Exclude on a path row, **Up**/**Down** to move between rows, the
  action bar, and adjacent form fields, and **Left**/**Right** across row
  buttons and the action bar; and right-click a path row for **Copy file/folder
  name** and **Copy full path** —
  plus **+ File…** and
  **+ Folder…** buttons; when the field sets `excludes = true` or
  `exclude_arg`, adds an **Include** / **Exclude** toggle that switches the
  entry placeholder to `Enter path or glob to skip` and the pickers to
  **− File…** / **− Folder…**, shows a green eye / red eye-with-slash icon
  beside **×** on each row that clicks to flip path rows between Include and
  Exclude, labels glob/pattern entries with a `glob` or `pattern` tag (shown in
  yellow with a `No matches` tooltip when it matches no included files or
  folders), and offers **Edit** and
  **Copy pattern** on them), or `list` (newline- or
  comma-separated values).
A `file` or `dir` entry holding a non-empty path that does not resolve to an
existing file or folder is outlined in red once focus leaves it (the outline
clears as soon as the path resolves or is emptied), and pressing **Enter** in
the entry flashes the outline while it is invalid.
- `label`, `default`, `placeholder`, `help`, `required` (`true`/`false`),
  `writable` (`true`/`false`, for `dir` fields checked against the allowed
  writable folder before running), `monospace` (`true`/`false`, for `text` and
  `multiline` fields), `excludes` (`true`/`false`, for `paths`
  fields), `exclude_arg` (CLI flag for excluded `paths` entries, implying
  `excludes = true`).
- `arg` (CLI flag such as `--prompt`, `-x`, `--verbose`, or `--key=`) or
  `positional = true` (mutually exclusive). Flags are passed first, followed by
  positional values; empty optional values are omitted.
- `options` (for `choice` and `slider`, separated by `|` or `,`, or declared
  in explicit option sections), and `min` / `max` (integer bounds for `int`).

Every active field value is also passed via `BASED_INPUT_<UPPER_ID>` (with `-`
replaced by `_`; `1`/`0` for `bool`, newline-joined for `list`/`paths`),
with `BASED_INPUT_<UPPER_ID>_EXCLUDE` for `paths` fields that enable excludes,
alongside `BASED_CURRENT_FILE`, `BASED_CURRENT_DIR`, `BASED_SANDBOX`,
and `BASED_WRITABLE_DIR` (when applicable).

### Sandboxing

When `bwrap` (bubblewrap) is installed and usable, the sandbox selector in the footer
offers three modes:

- **Read-Only Sandbox** (default): mounts the host filesystem read-only with a
  private ephemeral `/tmp`, restricting direct writes to host files.
- **Allow Writing to Folder…**: keeps the rest of the filesystem read-only and
  grants write access only to a standalone, user-chosen folder remembered across
  sessions in `script-state` (never implicitly defaulting to the active document
  or Folder Sidebar folder; starts unset as **Choose folder…** until picked, and
  named/pinned presets preserve their own saved writable folder).
- **No Sandbox**: runs the script directly with normal user permissions.

When the script has a `writable` output folder filled in but the selector is on
**Read-Only Sandbox**, the selector is outlined in yellow — switch to **Allow
Writing to Folder…** (with that folder allowed) or **No Sandbox** before running.
When the selector is on **Allow Writing to Folder…** but the filled destination
folder lies outside the allowed writable folder, the allowed-folder button is
outlined in yellow instead — allow a folder containing the destination, or
change the destination.

If `bwrap` is absent or blocked, **No Sandbox** is the only available mode and
the footer says **Bubblewrap sandboxing is unavailable**.
Running in that mode asks **Run without a sandbox?**; choose **Run
Without Sandbox** to proceed or **Cancel** to abort. When a named preset is
loaded unchanged, that prompt offers **Don't ask again for this preset** —
ticking it trusts that exact preset (its fields, sandbox mode, and writable
folder) for later unsandboxed runs, dialog or pinned, until the preset is
edited and saved again or deleted; editing a trusted preset makes it dirty
and the prompt returns. Trust is also bound to a hash of the script file and
its declared dependency files: changing any of them brings the prompt back
until the preset is trusted again. The sandbox modes are not
safe for untrusted code: scripts can still read accessible files and inherited
environment variables, and can use the network and desktop session services.
Only run scripts you trust.

### Output and errors

- All scripts close the dialog on launch and stream asynchronously on a
  background thread; click **Stop** (in the output tab's status bar or the
  status-bar **RUN SCRIPT** popover) to send `SIGTERM` to the script process
  group (escalating to `SIGKILL` after 500 ms). A background process cannot
  keep the run waiting indefinitely just by holding an output pipe open.
  Closing a running tab or quitting while a script is running asks before
  stopping its process group. **Save As** (`Ctrl+Shift+S` and the header
  button) is disabled while a script is running; once finished or stopped, it
  pre-fills a start-time timestamped filename (`<stem>-YYYY-MM-DD-HHMMSS.<ext>`)
  and, when saved, detaches the tab from the script into an ordinary editable
  file on disk.
- Scripts declaring `output = mixed` (the default) stream merged `stdout` and
  `stderr` continuously into a strictly read-only process output tab — with
  bold `stderr`, ANSI stripping, UTF-8/NUL sanitization, smart tail-following
  auto-scroll, 16 MiB head-trimming, a dimmed trailing `--- Exited (N) ---` /
  `--- Stopped ---` status line, inline **Rerun** / **Stop** icon controls in
  the status bar (refresh arrow and circle-slash stop icon), a clean read-only
  context menu (**Copy**, **Select All**, plus **Clear** (`Ctrl+Del`)
  while running),
  **Save As** (using `output_ext` if declared, or `.log`), and **Markdown
  Preview** once finished (while running, the `RO` mode field is dimmed and
  inactive; rerunning leaves preview). Named presets reuse their existing
  output tab on subsequent runs.
- Scripts declaring `output = stdout` stream `stdout` live into a strictly
  read-only process output tab, omitting the trailing `--- Exited (0) ---` line
  so the buffer stays pure `stdout` for copying, **Save As** (using
  `output_ext` if declared, or `.txt`), and **Markdown Preview**. In parallel,
  `stderr` streams into an inline read-only **Log** view toggled by a **Log**
  document-icon button in that tab's status bar (up to 16 MiB with head-trimming,
  a dimmed trailing `--- Exited (N) ---` status line, and a clean read-only
  context menu with **Copy**, **Select All**, and **Clear** (`Ctrl+Del`)
  while running;
  **Save As** and **Markdown Preview** are disabled while **Log** view is
  active). Lines on
  `stderr` beginning with `[log]` render in normal weight (with `[log]`
  stripped) and keep the **Log** icon neutral without showing a toast; unflagged
  non-whitespace `stderr` lines render in bold and tint the **Log** icon yellow;
  non-zero exits tint it red (on the active tab, showing a brief red-outlined
  exit-status popover such as `Exited (1)` above the **Log** button,
  auto-opening **Log** when `stdout` is empty and log content is present, or
  showing a plain error toast on a silent non-zero exit). **Show Log** warning
  and error toasts appear only when the script's tab is not the active tab,
  clicking through to focus the tab and toggle **Log** on.
- Scripts declaring `output = stderr` run quietly in the background (with the
  status-bar spinner and quit confirmation while running). `stdout` is
  discarded; `stderr` is buffered silently (up to 16 MiB with head-trimming)
  and surfaced via a **Show Output** toast and a transient **View stderr** row
  in the status-bar **Run Script** popover (tinting its gear icon/spinner
  yellow). Lines starting with `[log]` do not trigger the warning toast. A
  non-zero exit shows an error toast (also with **Show Output** if `stderr` is
  non-empty); a clean exit with no unflagged `stderr` completes silently.
