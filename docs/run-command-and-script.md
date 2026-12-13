# Run Command & Run Script Convergence

This note documents the streaming and form enhancements made to **Run Script**,
the rationale behind them, and how they position the bundled
`run-command.sh` script to potentially replace the dedicated **Commands** tab
in the **Run Command or Script** (`F9`) dialog.

---

## 1. Background & Rationale

**Run Command** was introduced alongside **Run Script** in the unified
**Run Command or Script** dialog to support shell commands that stream output
continuously into a strictly read-only process tab (with bold `stderr`, ANSI
stripping, smart tail-following auto-scroll, 16 MiB head-trimming, inline
**Clear** / **Rerun** / **Stop** controls, tab reuse, and graceful `SIGTERM`
cancellation).

Before these changes, **Run Script** always buffered output until the script
exited. Evaluating whether Run Script should adopt Run Command's continuous
capture highlighted two distinct use cases:

- **When buffered capture is ideal (`output = document`, the default):**
  Document-generating scripts (such as `prompt-packer.py` or
  `coding-project-report.py`) produce an *editable*, unsaved UTF-8 document.
  Buffering until exit keeps `stdout` byte-exact and separate from `stderr`,
  enforces strict UTF-8 / no-NUL / 16 MiB checks, tracks dirty state for save
  prompts, and leaves the dialog open on error so the user can adjust a field
  and re-run without leaving a half-written tab behind.
- **When buffered capture falls short:**
  Long-running scripts and parameterized task runners (builds, archives,
  linters, sync jobs) gave no progress visibility while running, discarded all
  output on cancellation, and did not fit an editable timestamped-document
  workflow.

Rather than replacing Run Script's buffered default, the design adds opt-in
streaming and per-run output selection so both workflows coexist cleanly—and
every capability added to support shell commands also benefits all other
scripts.

---

## 2. Changes Implemented

### 2.1 Shared streaming runner, `output = stream`, and graceful cancellation (`15d60ff`)

- **Shared streaming core (`src/core/commands.rs`, `src/core/scripts.rs`):**
  Extracted `run_streaming_prepared` so shell commands and streaming scripts
  share the exact same non-blocking `poll` loop, `StreamSanitizer`,
  `PYTHONUNBUFFERED=1`, and `SIGTERM` → 500 ms → `SIGKILL` process-group
  shutdown.
- **`OutputMode::Stream` (`output = stream`):**
  Scripts declaring `output = stream` close the dialog on launch and stream
  merged `stdout` and `stderr` into the same strictly read-only process output
  tab used by **Commands**, with **Clear** / **Rerun** / **Stop**, Markdown
  Preview after exit, tab reuse per named preset, and status-bar launcher
  integration (spinner and click-to-stop).
- **Generalized process tabs (`src/ui/window/tab.rs`, `src/ui/window/command_actions.rs`):**
  Replaced command-only fields in `ProcessTabState` with `ProcessKind::Command`
  and `ProcessKind::Script` so both features share one tab lifecycle and status
  bar.
- **Graceful cancellation for buffered scripts (`src/core/scripts.rs`):**
  Updated `collect_output` to send `SIGTERM` to the script process group and
  wait up to 500 ms before escalating to `SIGKILL`, giving scripts a chance to
  clean up temporary files and child processes on cancel.

### 2.2 Per-preset `output_field`, `monospace` inputs, and updated `run-command.sh` (`3d39737`)

- **Dynamic output selection (`output_field`):**
  Added the optional `output_field` header key referencing a `choice` field
  whose options are valid `output` values (`document`, `stream`, `none`,
  `none-unless-stderr`). `ScriptMetadata::effective_output` resolves the active
  mode at launch time (falling back to the header `output` if the field is
  hidden or disabled by a form rule). Because it is an ordinary `choice` field,
  the selection is automatically persisted in presets.
- **Monospace text fields (`monospace = true`):**
  Added `monospace = true/false` for `text` and `multiline` fields so command,
  code, and pattern inputs can render in monospace just like the **Commands**
  page.
- **Updated bundled `examples/scripts/run-command.sh`:**
  Replaced the old `output = none-unless-stderr` + checkbox layout with:
  - `output = stream` and `output_field = output`
  - Monospace **Command** (`multiline`, required)
  - Optional **Working Directory** (`dir`, defaulting to the active folder)
  - **Output** (`choice`): **Live Output Tab** (`stream`), **Warnings Only
    (stderr)** (`none-unless-stderr`), or **None** (`none`)

### 2.3 ANSI sanitization for buffered `stderr` (`ae33992`)

- Routed captured `stderr` in buffered `run_script` through `StreamSanitizer`
  so terminal color escape sequences (e.g. `ESC[31m` / `ESC[0m`) no longer
  appear as raw unprintable glyphs in `none-unless-stderr` tabs, summary
  toasts, or non-zero exit error dialogs. `output = document` `stdout` remains
  byte-exact.

---

## 3. Why the **Commands** Tab May Become Unnecessary

With these changes in place, **Scripts + `run-command.sh`** is now a functional
superset of the **Commands** tab:

| Capability | **Commands** tab | **Scripts** + `run-command.sh` |
| --- | --- | --- |
| Live streaming read-only tab (ANSI strip, bold `stderr`, auto-scroll, 16 MiB trim) | Yes | Yes (`Live Output Tab`) |
| Silent background run (no tab) | Yes (`None`) | Yes (`None`) |
| Open read-only tab only when `stderr` is non-empty | No | Yes (`Warnings Only (stderr)`) |
| Clear / Rerun / Stop + Markdown Preview on exit | Yes | Yes |
| Optional working directory (defaulting to active folder) | Yes | Yes |
| Monospace command editor | Yes | Yes |
| Bubblewrap sandboxing & per-preset unsandboxed trust | Yes | Yes |
| Named saved entries, status-bar pinning & stop from popover | Yes | Yes (via **Presets**) |
| User-customizable shell wrapper (e.g. `bash`, env setup) | No | Yes (editable script + one-click reinstall) |

The only remaining differences are structural:

1. **Flat list vs. Presets button:** **Commands** lists each saved command as a
   top-level row in its sidebar, whereas `run-command.sh` stores saved commands
   under the **Scripts** **Presets** popover (which already fits naturally with
   the rest of the Scripts layout, and pinned presets remain one click away in
   the status-bar launcher).
2. **Built-in vs. bundled script:** **Commands** is built into the binary,
   whereas `run-command.sh` lives in `$XDG_DATA_HOME/based/scripts/` (with
   one-click install/reinstall from the Scripts header and context menu).

### What retiring the **Commands** tab would simplify

Both tabs can coexist while `run-command.sh` is evaluated in everyday use. If
the **Commands** tab proves redundant later, retiring it is straightforward
because the streaming machinery is already shared:

- **Remove:** `src/ui/run_script_dialog/commands_page.rs`,
  `src/core/command_state.rs`, `BackgroundCommandRun`, the **Commands |
  Scripts** header switcher, and the separate commands section of the
  status-bar launcher popover.
- **Eliminate duplicate persistence & security code:** drop the separate
  `$XDG_DATA_HOME/based/commands` state file and its separate SHA-256 trust
  hash path, leaving `script-state` as the single source of truth.
- **Keep:** the shared streaming runner (`run_streaming_prepared`,
  `StreamSanitizer`, `trim_head_to_limit`) and the strictly read-only process
  output tab (`ProcessTabState` and its status-bar **Clear** / **Rerun** /
  **Stop** controls) as Run Script's `output = stream` backend.
