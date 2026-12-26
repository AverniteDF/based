# Based — User Guide

Based is a fast, single-window, tabbed plain-text and Markdown editor with
per-tab baseline comparison (**Diff Mode**), read-only **Markdown Preview**,
autosaved **Scratchpads**, an optional **Folder Sidebar**, and a local script
runner.

> **Tip:** Press `Ctrl+F` to search this guide, `Alt+P` (or `Ctrl+Shift+M`, or
> the status bar's **MODE** popover) to toggle between Markdown Preview and
> raw source, or `Ctrl+W` to close this tab.

---

## Getting Started

### Files, Tabs, and Scratchpads

- Open files in tabs with `Ctrl+O`, or create a new untitled tab with `Ctrl+N`.
  Each file path can be open in at most one tab; opening it again focuses the
  existing tab (or reloads it if it is already active).
- Click the **Open** dropdown to open recent files, type a path directly, or
  open one of five color-coded **Scratchpads**. Scratchpads save automatically
  and can be reopened by color across sessions.
- Right-click the document title in the header bar or any saved tab to copy its
  file name or full path, or to open its folder in the sidebar.
- Press `Alt+PgUp` / `Alt+PgDn` or use the mouse Back/Forward buttons to retrace
  your recent tab visits. Hold `Alt` to reveal the Back/Forward buttons in the
  top-right corner of the editor, then click them or type `<` / `>`.

### Markdown Preview (`Alt+P`)

- Any tab can be toggled between plain-text editing and read-only
  **Markdown Preview** with `Alt+P` (or `Ctrl+Shift+M`) or from
  the editor status bar's **MODE** popover. Clicking the **Markdown
  Preview** label in preview's status bar exits preview.
- Preview renders headings, emphasis, lists, task lists, blockquotes, inline
  and fenced code, horizontal rules, GFM tables, and clickable links (opening
  web links in your browser and relative file links in a tab).
- `Ctrl+F`, `F3` / `Shift+F3`, text selection, and **Copy Selected Text** all
  work inside Markdown Preview.

### Folder Sidebar (`Ctrl+B`)

- Press `Ctrl+B` to show or hide the Folder Sidebar, or `Ctrl+Shift+O` to open
  a folder.
- Use the Up button or `Ctrl+Alt+Up` (whenever the sidebar is open) to move the
  sidebar to the parent folder. If a file or folder row had focus, the folder
  just left becomes selected and focused, or the first row if that folder is
  not listed; otherwise focus stays put.
- Use the sidebar status bar to search files in the open folder, toggle hidden
  files, or view/restore items in Trash.
- Right-click files and folders in the sidebar to create, rename, copy, delete,
  or open them in a terminal.

### Baselines and Diff Mode (`F5`)

- A **baseline** is a private copy of a saved file that you can compare
  against your live edits without needing Git.
- Save a file and click **Create Baseline** in the header. After editing the
  file, press `F5` or click **Review Changes (F5)** to enter **Diff Mode**.
- In Diff Mode, step through changes hunk by hunk, **Accept** changes you want
  to stage for the baseline, or **Undo** them. Click **Confirm** to write the
  accepted changes to the baseline. If the live file has unsaved edits, Based
  asks to save it first.
- Press `Esc` to leave the full comparison. If there are unconfirmed accepts,
  Based asks before discarding them. Manage or link existing baselines under
  **Manage App… → Baselines** (`Ctrl+,`).

---

## Editing Highlights

### Lossless Indentation

- `Tab` indents every touched line in a selection (including empty lines), or
  inserts one indent step at the cursor when nothing is selected.
- `Shift+Tab` removes one full step from every touched line (or the current
  line with no selection). If any participating line lacks a full step, it
  silently does nothing so relative indentation is never flattened.
- When a selection spans **multiple lines**, `Space` adds 1 ASCII space to
  every touched line and `Shift+Space` removes 1 ASCII space (silently aborting
  if any line has no leading space). `Alt+Space` and `Alt+Shift+Space` do the
  same while skipping truly empty lines (unindented non-empty lines still
  block `Alt+Shift+Space`; note that some desktop environments capture
  `Alt+Space` for the window menu). Right-click a multi-line selection and
  open **Edit Indentation** to see all six menu options.
- **Double** (`Ctrl+]`) and **Halve** (`Ctrl+[`) scale leading spaces or tabs
  across the selection (or the whole document when nothing is selected).
- Literal tabs are always preserved and never silently converted to spaces.
- With **Auto Indentation** enabled, pressing `Backspace` immediately after
  `Enter` erases all of the newly inserted indentation in one undo step, and
  pressing `Enter` again leaves the blank line empty while keeping the new line
  indented.

### Insert and Trim Whitespace

- Press `Alt+I` / `Alt+Ins` in the editor (or right-click → **Insert**) for
  **Emoji** (`Ctrl+.`), **Symbol…** (`Alt+.`), **File Path…**, **Folder Path…**,
  and **Text from File…**.
- Open **Format** (`Alt+F` in the editor, or right-click → **Format**) for
  **Edit Indentation**, **Trim Whitespace** (`Alt+Del`),
  **Change Case** (`Alt+C`), **Wrap Lines** (`Alt+Enter`), and
  **Sort** (`Alt+S`: ascending/descending case-insensitive, case-sensitive, and
  natural sorting, reverse order, and duplicate removal).
- Press `Alt+Backspace` in the editor to trim trailing whitespace directly from
  the selected lines or the whole document.

### Status Bar Indicators

- Click the line-ending field (`Unix (LF)` / `Windows (CRLF)` / `Mixed`) to
  convert line endings across the document.
- Click the mode field (`INS` / `OVR` / `RO`) to open the **MODE** popover,
  where you can toggle **Read Only** (`Alt+R`) and **Markdown Preview**
  (`Alt+P`).
- The colored square next to the status counts flags whitespace issues (mixed
  indentation, mixed whitespace, non-empty blank lines, or trailing
  whitespace). Click it to jump to the next issue, or hold `Alt` (or
  right-click when multiple issue types exist) to choose which type to find.

---

## Tools & Customization

- **Manage App…** (`Ctrl+,`): Configure fonts, color themes (**Appearance**),
  auto-indentation, tab width, spaces per indent, **Spell Check Language**,
  session restore and recent-history remembering (**Behavior**), and saved
  baselines (**Baselines**).
- **Run Script…** (`F9`): Run local executable scripts against the current
  document or folder, with optional parameter forms, sandboxed execution modes,
  and pinned presets. See [scripts.md](scripts.md) for the script authoring
  guide.
- **Open Terminal** (`Ctrl+T`): Opens a terminal in the active document's or
  sidebar's folder.
- **Compare…** (`Ctrl+Alt+C`): Opens the **Compare** dialog to pick two files
  or two folders, with a **Recent Comparisons** list.

---

## Keyboard Shortcuts

### Files & Tabs

| Shortcut | Action |
| --- | --- |
| `Ctrl+N` | New File |
| `Ctrl+O` | Open File |
| `Alt+O` | Toggle Open File menu |
| `Ctrl+Shift+O` | Open Folder in Sidebar |
| `Ctrl+S` | Save |
| `Ctrl+Shift+S` | Save As (or Save a Copy for scratchpads) |
| `F2` | Rename or Move |
| `Ctrl+R` | Reload from Disk |
| `Ctrl+W` | Close Tab |
| `Ctrl+Q` | Quit |

### Navigation & View

| Shortcut | Action |
| --- | --- |
| `Ctrl+Tab` / `Ctrl+PgDn` | Next Tab |
| `Ctrl+Shift+Tab` / `Ctrl+PgUp` | Previous Tab |
| `Alt+PgUp` / `Alt+PgDn` | Go Back / Go Forward in Tab History |
| `Alt+<` / `Alt+>` | Go Back / Go Forward while the tab-history buttons are shown |
| `Alt+Right-click` / `Alt+Menu` | Open the active tab's header menu (in the editor, Markdown Preview, Diff Mode, or Folder Compare content) |
| `Ctrl+B` | Toggle Folder Sidebar |
| `Alt+B` | Toggle Folder popover (reveals sidebar or opens folder dialog) |
| `Ctrl+Alt+Up` | Move Folder Sidebar to parent folder (when sidebar is open) |
| `Left` / `Backspace` | In the Folder Sidebar: collapse, select parent row, or move the sidebar root up |
| `Ctrl+Alt+B` | Open Folder dialog (path entry, Browse…, and recent folders) |
| `Alt+P` / `Ctrl+Shift+M` | Toggle Markdown Preview |
| `Alt+Z` / `Alt+W` | Toggle Word Wrap |
| `Alt+R` | Toggle Read Only |
| `F11` | Toggle Fullscreen |

### Search

| Shortcut | Action |
| --- | --- |
| `Ctrl+F` | Find (editor and Markdown Preview) |
| `Ctrl+H` | Replace |
| `F3` / `Shift+F3` | Find Next / Find Previous |
| `Ctrl+Shift+F` | Find in Files |
| `Ctrl+G` / `Ctrl+L` | Go to Line |

### Editing & Indentation

| Shortcut | Action |
| --- | --- |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V` | Cut / Copy / Paste |
| `Ctrl+A` | Select All |
| `Ctrl+.` | Insert Emoji |
| `Alt+.` | Insert Symbol |
| `Alt+I` / `Alt+Ins` | Open the Insert menu (in an editable editor tab) |
| `Alt+F` | Open the Format menu (in an editable editor tab) |
| `Alt+Del` | Open the Trim Whitespace menu (in an editable editor tab) |
| `Alt+Backspace` | Trim trailing whitespace (in an editable editor tab) |
| `Alt+C` | Open the Change Case menu (in an editable editor tab) |
| `Alt+Enter` | Open the Wrap Lines menu (in an editable editor tab) |
| `Alt+S` | Open the Sort menu (in an editable editor tab with 2+ lines) |
| `Tab` / `Shift+Tab` | Indent / Lossless Outdent |
| `Space` / `Shift+Space` | Add / Remove 1 Space (multi-line selection) |
| `Alt+Space` / `Alt+Shift+Space` | Add / Remove 1 Space, skipping truly empty lines (multi-line selection) |
| `Ctrl+Space` / `Ctrl+Shift+Space` | Find Next / Previous Advertised Whitespace Issue (hold Alt for the secondary type) |
| `Ctrl+]` / `Ctrl+[` | Double / Halve Indentation |

### Review, Tools & Help

| Shortcut | Action |
| --- | --- |
| `F5` | Enter Diff Mode after creating a baseline with the header button |
| `F12` / `Shift+F12` | Select next / previous unrecognized word (when spell check is enabled) |
| `Ctrl+F12` | Edit Personal Dictionary |
| `Ctrl+,` | Manage App (Appearance, Behavior, Baselines) |
| `F9` | Run Script |
| `Ctrl+T` | Open Terminal |
| `Ctrl+Alt+C` | Compare files or folders |
| `F1` | Open this User Guide |
