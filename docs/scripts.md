# Writing Scripts for Based

`based`'s **Run Script…** (`F9`) feature lets you run local executable
scripts from a dynamically generated GUI form and open their `stdout` directly
in the current tab if it is empty and untitled, or in a new tab otherwise.

This document specifies everything needed to write, install, and debug your own
scripts.

---

## 1. Script Location & Discovery

`based` discovers scripts in:

```text
$XDG_DATA_HOME/based/scripts/
# normally ~/.local/share/based/scripts/
```

- The folder is scanned every time the **Run Script** dialog opens, so adding,
  editing, or removing scripts takes effect immediately without restarting
  `based`.
- Regular files and symlinks to regular files are listed. Subdirectories and
  dot-files (names starting with `.`) are ignored.
- Scripts are sorted case-insensitively by their display `name`, then by file
  name.
- You can also run a script stored anywhere on disk using **Browse…** in the
  dialog header.

### Executability & Shebang

Scripts are executed directly by the OS (never passed through a shell). Every
script must:

1. Have execute permission (`chmod +x my-script.py`).
2. Start with a valid shebang line (for example `#!/usr/bin/env python3`,
   `#!/usr/bin/env bash`, `#!/usr/bin/env node`, or `#!/usr/bin/env lua`).

A non-executable file still appears in the sidebar. Selecting it shows a
warning in the right-hand pane and disables **Run**. Right-click its row and
choose **Make executable** to change permissions without running
the script. For scripts outside Based's scripts folder, **Install script**
creates an executable copy in that folder.

---

## 2. Metadata Comment Block

A script may include a metadata block within its first **64 KiB** (valid UTF-8)
describing its title, defaults, and GUI input fields. Scripts without a
metadata block are still runnable — they display their file name stem, define
no input fields, default to `sandbox = read-only` and `output_ext = txt`, and
receive the standard `BASED_*` context environment variables.

### Syntax

The block is delimited by `--- based-script ---` and
`--- end-based-script ---` inside comments using `#`, `//`, or `--`:

```python
#!/usr/bin/env python3
# --- based-script ---
# name = My Tool
# description = Short summary shown above the form.
# sandbox = read-only
# output_ext = md
#
# [field.target]
# label = Input File
# type = file
# required = true
# positional = true
# help = Choose a UTF-8 text file
# --- end-based-script ---
```

Rules:

- The opening marker line determines the comment prefix (`#`, `//`, or `--`).
  Every line inside the block must begin with that same prefix (optional
  leading whitespace is allowed).
- Blank lines and `#`-comment lines inside the block are ignored.
- Entries use `key = value`. Surrounding whitespace is trimmed; values are
  unquoted plain text and may not contain control characters.
- Unknown keys, duplicate keys, duplicate field IDs, and unclosed blocks
  produce a line-numbered diagnostic in the dialog and disable **Run**.

### Top-Level Header Keys

Header keys appear before the first `[field.<id>]` section. All are optional:

| Key | Default | Description |
| --- | --- | --- |
| `name` | File name stem | Display name shown in the sidebar and form header |
| `description` | *(empty)* | Short description shown under the script title |
| `sandbox` | `read-only` | Initial sandbox mode: `read-only`, `writable-dir`, or `none` (user overrides, field drafts, and named per-script presets are remembered across sessions in `$XDG_DATA_HOME/based/script-state` via the **Presets** menu) |
| `output` | `document` | `document` opens `stdout` as an editable document on success; `stream` streams `stdout` and `stderr` live into a strictly read-only process output tab; `none` discards `stdout` and opens nothing (for side-effect-only scripts); `none-unless-stderr` discards `stdout` but opens the captured `stderr` as a document on success when it has content |
| `output_field` | *(none)* | Optional ID of a `choice` field whose options are valid `output` values (`document`, `stream`, `none`, `none-unless-stderr`); overrides `output` per run and per preset (falls back to `output` if the field is hidden or disabled) |
| `output_ext` | `txt` | Extension for the timestamped output window title (`<stem>-YYYY-MM-DD-HHMMSS.<ext>`) and **Save As** initial name. ASCII alphanumeric, up to 16 characters (leading `.` stripped) |
| `form_version` | `1` | Form syntax version. Only `1` is supported. |

### File dependencies

Declare each required sibling file in its own `[dependency.<id>]` block:

```python
# [dependency.prompt_packer]
# file = prompt-packer.py
```

The ID follows the same naming rules as a field ID. `file` must be a single
filename with no slash, and cannot be `.` or `..`. Based checks for a readable
regular file beside the script after resolving any symlink to the script.
The dependency file itself need not be executable. Dependencies can be declared
independently of fields and form rules.

Missing dependencies are listed in Run Script and block regular and pinned
launches. Based checks on discovery, selection, and launch, without running the
script or its dependencies. **Install script** copies only the selected script.
Keep runtime checks for terminal use and in case a file disappears after launch.

---

## 3. Input Fields (`[field.<id>]`)

Each `[field.<id>]` section defines one input control, rendered in declaration
order.

- `<id>` must be 1–64 ASCII characters, start with a letter or `_`, and contain
  only letters, digits, `_`, or `-`. IDs must be unique within a script even
  after uppercasing and replacing `-` with `_` (for example, `my-file` and
  `MY_FILE` cannot both be used).

### Field Types

| `type` | Widget | Value Passed | Extra Keys |
| --- | --- | --- | --- |
| `text` | Single-line text entry | Trimmed string | `default`, `placeholder` |
| `multiline` | Word-wrapped multi-line text box (**Up**/**Down** on the first/last visual line moves focus to adjacent fields) | Trimmed string | `default`, `placeholder` |
| `int` | Integer spin button (digits only, plus leading `-` when `min < 0`; **+**/**-** steps by 1 when `min >= 0`; **Up**/**Down** navigates focus to adjacent fields) | Base-10 integer string | `default`, `min`, `max` |
| `bool` | Checkbox | Flag only when checked (`1` / `0` in env) | `default` (`true`/`false`/`1`/`0`) |
| `choice` | Dropdown menu | Selected option value | `options` or explicit option sections, `default` |
| `slider` | Stepped horizontal scale with tick marks and a live value readout below the track (**Left**/**Right** adjusts the value; **Up**/**Down** navigates focus to adjacent form fields) | Selected option value | `options` or explicit option sections, `default` |
| `file` | Text entry + **Browse…** file picker | Trimmed path string | `default`, `placeholder` |
| `dir` | Text entry + **Browse…** folder picker | Trimmed path string | `default`, `placeholder` |
| `paths` | Multi-path list with a path entry (press **Enter** to add an existing path; supports `~` and relative paths; duplicates flash the existing row green; double-click a row, press **Enter**/**F2** on a focused row, or right-click → **Edit** to edit in place; press **Delete**/**BackSpace** to remove a focused row, **Space** to toggle Include/Exclude on a path row, **Up**/**Down** to move between rows, the action bar, and adjacent fields, and **Left**/**Right** across row buttons and the action bar; right-click a path row for **Copy file/folder name** and **Copy full path**) plus **+ File…** and **+ Folder…**. When `excludes = true` or `exclude_arg` is set, adds an **Include** / **Exclude** mode toggle (switching the entry placeholder to `Enter path or glob to skip` and the pickers to **− File…** / **− Folder…**), shows a green eye / red eye-with-slash status icon beside **×** on each row (clickable on path rows to flip Include ↔ Exclude), marks glob/pattern entries with a `glob` or `pattern` tag (highlighted yellow with a `No matches` tooltip when it matches no included files or folders), and offers **Edit** / **Copy pattern** on them | List of absolute paths (plus optional excluded paths/globs) | `excludes`, `exclude_arg` |
| `list` | Multi-line text box split on newlines and commas (**Up**/**Down** on the first/last visual line moves focus to adjacent fields) | List of trimmed non-empty strings | `default`, `placeholder` |

### Field Keys

| Key | Required | Description |
| --- | --- | --- |
| `type` | Yes | One of the ten field types above |
| `label` | No | Human-readable label (defaults to `<id>`). For `bool` checkboxes, `**bold**` spans are rendered in bold. |
| `default` | No | Initial widget value. For `int`, must parse as an integer; for `bool`, `true`/`false`/`1`/`0`; for `choice` and `slider`, must be a declared value. If omitted, the first option is selected. |
| `placeholder` | No | Hint text for `text`, `multiline`, `file`, `dir`, and `list` |
| `help` | No | Dimmed caption rendered below the control |
| `required` | No | `true` or `false` (default `false`). When `true`, **Run** stays disabled until the field has a non-empty value |
| `arg` | No | CLI flag to pass this field (for example `--prompt`, `-x`, `--verbose`, or `--format=`). Mutually exclusive with `positional = true` |
| `positional` | No | `true` or `false` (default `false`). Appends value(s) as positional CLI arguments after all flags. Mutually exclusive with `arg` |
| `writable` | No (`dir`) | `true` or `false` (default `false`). Marks a `dir` field as an output directory so Run Script verifies before launching that a non-empty value exists and stays inside the allowed writable folder |
| `monospace` | No (`text`, `multiline`) | `true` or `false` (default `false`). Renders the input in a monospace font |
| `excludes` | No (`paths`) | `true` or `false` (default `false`). Enables Include/Exclude mode on a `paths` field so users can also add excluded paths or glob patterns (also implied by `exclude_arg`) |
| `exclude_arg` | No (`paths`) | CLI flag used to pass each excluded path or glob from a `paths` field (for example `--exclude` or `--exclude=`). Implies `excludes = true` |
| `options` | For `choice` & `slider` without explicit option sections | Discrete choices separated by bare pipe characters (see example below), or by commas if no pipe is present. Duplicate entries are ignored |
| `min` / `max` | No (`int`) | Optional integer lower/upper bounds (`min` must be `<= max`) |
| `visible_when` / `enabled_when` | No | Boolean expressions controlling whether the field is shown or editable (default `true`) |
| `required_when` | No | Boolean expression that can make an active field required (default `false`); a static `required = true` takes precedence |

Example `options` lines (use bare `|` characters, or `,` if no `|` is present):

```ini
options = low | medium | high
options = 2, 4, 8
```

### Sections, labeled options, and validation

`[section.<id>]` groups subsequent fields until the next section. Fields
before the first section appear ungrouped. Sections accept `label` (defaults to
the ID) and `help`. When every field in a section is hidden by `visible_when`
(and the section has no visible rule diagnostic), the section heading and
container hide automatically. To separate a choice or slider's stable value from its
display label, use `[field.<id>.option.<value>]` sections after the field
instead of `options`. Values have 1–64 ASCII letters, digits, hyphens, or
underscores. The widget uses `label`; defaults, expressions, presets, and
script inputs use the value. Deleting a selected value from a schema makes the
saved selection invalid until the user picks another.

```ini
[section.focus]
label = Focus

[field.features]
type = bool
label = Propose new features

[field.bugs]
type = bool
label = Find bugs
default = true

[field.goals]
type = multiline
label = Product Goals
visible_when = checked("features")

[field.latitude]
type = slider
default = incremental

[field.latitude.option.incremental]
label = Incremental Improvement

[field.latitude.option.redesign]
label = Radical Redesign

[rule.select_focus]
assert = checked("features") || checked("bugs")
target = section.focus
message = Select at least one focus.
```

Add the script's comment prefix to each line. A `[rule.<id>]` needs a boolean
`assert` and a plain-text `message`. An optional `when` guards the assertion.
`target` may be `field.<id>` or `section.<id>`; omit it for a form-wide
message. `severity = warning` shows a message without blocking Run, while
`severity = error` (the default) blocks launch. Field-targeted rules are
skipped while their field is inactive. An unchecked checkbox counts as a
present value: use `checked()` to require a checked box.

Expressions support `true`, `false`, signed 64-bit integer literals, quoted
strings (with `\"` and `\\` escapes), `null`, and the following helpers:

| Expression | Result |
| --- | --- |
| `value("id")` | A scalar field's typed value or `null` if inactive or invalid |
| `checked("id")` | Whether a boolean field is active and checked |
| `empty("id")` | Whether a field is absent or empty; `false` and `0` are present |
| `count("id")` | Number of items in an active `list` or `paths` field, otherwise zero |

Use parentheses, then `!`, integer comparisons (`<`, `<=`, `>`, `>=`),
equality (`==`, `!=`), `&&`, and `||` in that precedence order. `&&` and `||`
short-circuit. Equality compares matching types or `null`; an ordering
comparison involving `null` is false. Helpers require literal field IDs.
Include parentheses to separate comparisons; chains like `1 < value("n") < 3`
are invalid. Circular visibility and enablement dependencies are also invalid.
Limits: 128 fields, 128 rules, 512 additional section/option/rule/dependency headers, and
128 parser steps and 24 levels of expression nesting per expression.

Based evaluates the rules locally, including when running pinned presets.
Hidden or disabled fields retain their drafts but do not participate in the
form or get passed to the executable. Expressions cannot change answers, read
files, or execute commands. File, folder, and multi-path inputs are checked
and resolved to absolute paths before launch. Scripts should still validate
their inputs when invoked directly.

---

## 4. Parameter Passing

When the user clicks **Run**, `based` passes active field values through CLI
arguments (according to `arg` / `positional`) **and** through environment
variables.

### CLI Arguments

1. All `arg` flags are emitted first, in field declaration order.
2. All `positional = true` fields are emitted afterward, in field declaration
   order.
3. Empty optional values are omitted so your script's own defaults and mutually
   exclusive CLI options work naturally.
4. Formatting per field type:
   - **`text`, `multiline`, `int`, `choice`, `slider`, `file`, `dir`:**
     - If `arg` ends with `=`, emits one argument `<arg><value>` (e.g.,
       `--format=markdown`).
     - Otherwise emits two arguments `[<arg>, <value>]` (e.g.,
       `--top`, `15`).
     - If `positional = true`, emits `[<value>]`.
   - **`bool`:**
     - When checked: emits `[<arg>]` (or `["true"]` if `positional = true`).
     - When unchecked: emits nothing.
   - **`list`, `paths`:**
     - Emits `[<arg>, <item>]` (or `<arg><item>` if `arg` ends with `=`) once
       for each non-empty item, or `[<item>]` per item when `positional = true`.
     - For `paths` fields with `exclude_arg`, each excluded path or glob is
       also emitted using `exclude_arg` (with the same `=` rule).
   - **Neither `arg` nor `positional = true`:**
     - No CLI arguments are emitted; read the value from its environment
       variable instead.

### Environment Variables & Working Directory

Every invocation receives:

| Variable | Value |
| --- | --- |
| `BASED_INPUT_<UPPER_ID>` | Value of field `<id>` (`-` replaced by `_`, uppercased). `1` or `0` for `bool`; newline-joined (`\n`) for `list` and included `paths`; empty string if unset |
| `BASED_INPUT_<UPPER_ID>_EXCLUDE` | Newline-joined (`\n`) excluded paths and globs for a `paths` field with `excludes = true` or `exclude_arg` (omitted otherwise) |
| `BASED_CURRENT_FILE` | Canonical absolute path of the invoking window's open file (omitted for untitled windows) |
| `BASED_CURRENT_DIR` | Parent directory of `BASED_CURRENT_FILE` (omitted for untitled windows) |
| `BASED_SANDBOX` | Active **Safety** mode: `read-only`, `writable-dir`, or `none` |
| `BASED_OUTPUT` | Declared output mode: `document`, `stream`, `none`, or `none-unless-stderr` |
| `BASED_WRITABLE_DIR` | Path of the allowed writable directory (set only when `BASED_SANDBOX=writable-dir`) |

If the invoking window has a saved file, the script's working directory (`cwd`)
is set to `BASED_CURRENT_DIR`. `stdin` is always connected to `/dev/null`.

---

## 5. Safety & Sandboxing

When `bwrap` (bubblewrap) is installed and user/mount namespaces are permitted
by the host, the sandbox selector in the dialog footer offers three modes:

- **Read-Only Sandbox** (`sandbox = read-only`):
  ```text
  bwrap --die-with-parent --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp -- <script> [args...]
  ```
  The host filesystem is mounted read-only, with private ephemeral `/tmp` for
  temporary writes. This hides existing host files under `/tmp` from the script.
- **Allow Writing to Folder…** (`sandbox = writable-dir`):
  Same as above, plus `--bind <dir> <dir>` to permit direct writes inside the
  user-selected folder as well.
- **No Sandbox** (`sandbox = none`):
  Executes `<script> [args...]` directly with normal user permissions.

If `bwrap` is unavailable or blocked, **No Sandbox** is the only available
mode. Selecting a script that defaults to `none` or running without bubblewrap
does not bypass confirmation: choose **Run Without Sandbox** in the **Run
without a sandbox?** prompt to proceed. The one exception is a named preset
the user previously trusted in that prompt (**Don't ask again for this
preset**): later unsandboxed runs of that exact preset skip the prompt while
bubblewrap is available and the preset is unchanged; editing and re-saving
the preset, or deleting it, ends the trust. Trust is stored with a hash of
the script file and its declared dependencies, so changing any of them also
ends it until the preset is trusted again in the prompt.

**Only run scripts you trust.** These modes restrict direct filesystem writes,
not reads, the inherited environment, the network, or desktop session services.
They are not an isolation boundary for untrusted scripts.

---

## 6. Output, Errors & Limits

- **Saved presets:** Run Script's drafts, presets, and pins share a 1 MiB
  state file at `$XDG_DATA_HOME/based/script-state` (normally
  `~/.local/share/based/script-state`). If an explicit preset or pin change
  cannot be saved, Based reports the error and keeps the previous state.
  If a pre-release build wrote an oversized file, back it up and reduce the
  original below 1 MiB before reopening Run Script.
- **Asynchronous & cancellable:** Scripts run on a background thread. Clicking
  **Cancel** (or closing the dialog) sends `SIGTERM` to the script process
  group and escalates to `SIGKILL` after 500 ms.
  A background process that holds an output pipe open does not delay
  completion indefinitely; keep output-producing jobs in the foreground.
- **`output = stream` (live process output tab):** closes the dialog on launch
  and streams `stdout` and `stderr` continuously into a strictly read-only
  process tab (with bold `stderr`, ANSI stripping, UTF-8/NUL sanitization,
  smart tail-following scroll, 16 MiB head-trimming, a dimmed trailing
  `--- Exited (N) ---` / `--- Stopped ---` line, and inline **Clear** /
  **Rerun** / **Stop** controls). `PYTHONUNBUFFERED=1` is set automatically.
  Named presets reuse their existing output tab on subsequent runs.
- **`output = none` (instead of a document):** on exit status `0`,
  `stdout` is discarded (its encoding is not validated) and no tab opens;
  the first non-empty `stderr` line still shows as a summary toast. The
  16 MiB capture cap still applies, so redirect verbose output to `stderr`
  or `/dev/null` yourself. Failures behave as below.
- **`output = none-unless-stderr`:** on exit status `0`, `stdout` is
  discarded as for `output = none` (encoding not validated, 16 MiB cap
  still applies). If the captured `stderr` has any non-whitespace content,
  it opens as a read-only document with a timestamped title instead of a
  summary toast, accompanied by the info toast
  **The script wrote to standard error**; whitespace-only `stderr` opens
  nothing and shows no toast. The read-only document is clean, so closing
  it never prompts; **Save As** keeps a copy, and toggling **Read Only**
  off in the status bar makes it editable. The `stderr` text is sanitized of
  ANSI escape sequences, invalid UTF-8, and NUL bytes (and includes the
  truncation marker past 256 KiB), and `output_ext` names this document. Emit on
  `stderr` only detail the user
  should read in full — redirect routine progress chatter to `stdout` or
  `/dev/null` so clean runs stay tab-free. Failures behave as below (the
  error dialog, not a document).
- **`stdout` → editor tab (on exit status `0`, the default):**
  - Must be valid UTF-8, contain no NUL bytes, and not exceed **16 MiB**
    (matching `based`'s document limit). Exceeding 16 MiB stops the script
    and reports an error.
  - Output above **1 MiB** opens with a warning toast that Diff Mode may be
    slow.
  - If the active tab is empty and untitled (outside Diff Mode), it is
    reused in place; otherwise a new tab is opened. The output opens
    editable with a timestamped unsaved title
    (`<stem>-YYYY-MM-DD-HHMMSS.<ext>`), pre-filled in **Save As**. Closing a
    non-empty output tab without saving prompts **Save changes?** like any
    other unsaved document.
  - Literal tabs in `stdout` are preserved in the editable output.
- **`stderr`:**
  - Captured up to **256 KiB** (further bytes are drained and truncated with
    `… (stderr truncated)` so the child never blocks on a full pipe).
  - On exit status `0`, the **first non-empty line** of `stderr` (up to 140
     characters) is shown as an info toast unless a
     large-output warning takes precedence. Emit a concise one-line
     summary on `stderr` if you want status feedback in the UI. Exception:
     `output = none-unless-stderr` opens the `stderr` itself as a document
     (with the generic **The script wrote to standard error** toast)
     instead of summarizing its first line.
  - On any non-zero exit status, the **Run Script** dialog stays open and shows
    an error dialog containing the exit code and captured `stderr` so the user
    can adjust inputs and retry.

---

## 7. Complete Examples

### Minimal Bash script (environment variables only)

```bash
#!/usr/bin/env bash
# --- based-script ---
# name = Sort Unique Lines
# description = Sort and deduplicate lines from a chosen text file.
# sandbox = read-only
# output_ext = txt
#
# [field.target]
# label = Input File
# type = file
# required = true
#
# [field.reverse]
# label = Reverse order
# type = bool
# default = false
# --- end-based-script ---
set -euo pipefail

args=(-u)
if [[ "${BASED_INPUT_REVERSE:-0}" == "1" ]]; then
  args+=(-r)
fi

sort "${args[@]}" -- "$BASED_INPUT_TARGET"
echo "Sorted $(basename "$BASED_INPUT_TARGET")" >&2
```

### Node.js / JavaScript script (`//` comment prefix)

```javascript
#!/usr/bin/env node
// --- based-script ---
// name = Pretty-Print JSON
// description = Format a JSON file with configurable indentation.
// sandbox = read-only
// output_ext = json
//
// [field.file]
// label = JSON File
// type = file
// required = true
// positional = true
//
// [field.indent]
// label = Spaces per indent
// type = slider
// arg = --indent
// options = 2 | 4
// default = 2
// --- end-based-script ---

const fs = require("fs");
const args = process.argv.slice(2);
const indentIdx = args.indexOf("--indent");
const spaces = indentIdx >= 0 ? Number(args[indentIdx + 1]) : 2;
const filePath = args[args.length - 1];

const data = JSON.parse(fs.readFileSync(filePath, "utf8"));
process.stdout.write(JSON.stringify(data, null, spaces) + "\n");
console.error(`Formatted ${filePath} (${spaces}-space indent)`);
```

### Shipped Reference Scripts

See the ready-to-use scripts in `examples/scripts/`:

- [`examples/scripts/prompt-packer.py`](../examples/scripts/prompt-packer.py) —
  a full-featured script demonstrating `paths`, `multiline`, `list`, `slider`,
  and `int` fields.
- [`examples/scripts/coding-project-report.py`](../examples/scripts/coding-project-report.py) —
  a project-review prompt builder demonstrating `[dependency.<id>]`, sections,
  labeled `slider` options, `visible_when`, and error/warning `[rule.<id>]`
  validations while delegating file packing to `prompt-packer.py`.
- [`examples/scripts/create-archive.sh`](../examples/scripts/create-archive.sh) —
  a Bash + `tar` archive builder (`.tar.gz`, `.tar.xz`, `.tar`)
  demonstrating `sandbox = writable-dir` and `BASED_WRITABLE_DIR` with `paths`,
  `text`, `choice`, `bool`, `list`, and `dir` fields.
- [`examples/scripts/run-command.sh`](../examples/scripts/run-command.sh) —
  runs a shell command typed into its monospace `command` field (`sh -c`) with
  an optional **Working Directory** (defaulting to the active folder) and an
  **Output** selector wired via `output_field` (**Live Output Tab** → `stream`,
  **Warnings Only (stderr)** → `none-unless-stderr`, or **None** → `none`,
  defaulting to `stream`). Save each command worth reusing as a named preset
  (which remembers its command, working directory, output mode, and sandbox
  settings); the script defaults to `sandbox = none`, so the unsandboxed
  confirmation applies until a preset chooses a sandbox or the user trusts that
  preset in the confirmation prompt.
