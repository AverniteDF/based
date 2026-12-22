# CLI Compare (`based --compare <A> <B>`) — Deferred Plan

> **Status:** deferred from Phase 5 (session restore was implemented first).
> The existing GUI compare tabs (`open_file_pair_compare` and
> `open_folder_pair_compare` in `src/ui/window/folder_compare_actions.rs`) are
> already in place, so this change only adds the CLI entry point and
> single-instance forwarding.

## 1. Goal

Allow launching a file or folder comparison directly from a terminal, script,
or `git difftool`:

```sh
based --compare <A> <B>
```

- **Two folders:** opens a Folder Compare tab (`open_folder_pair_compare`).
- **Two files:** opens a Compare Files tab (`open_file_pair_compare`).
- **Mixed (file and folder):** refuses with an error message on stderr (or a
  window error dialog when forwarding to an already-running instance).
- **Identical canonical paths:** refused using the existing compare-tab rule.
- **Already open pair `{A, B}` (in either order):** focuses the existing
  compare tab via `TabWorkspace::tab_for_pair`.

## 2. Why `HANDLES_COMMAND_LINE` is needed

Today [src/main.rs](../src/main.rs) builds `adw::Application` with
`ApplicationFlags::HANDLES_OPEN`, passes argv through `app.run_with_args`, and
receives positional files/folders through `connect_open` →
`ui::window::open_paths`.

Plain argv parsing *before* `app.run_with_args` stops GLib from rejecting
`--compare`, but it does **not** forward the compare request to an
already-running primary instance. Using `HANDLES_COMMAND_LINE` lets GLib
validate the flag locally and route the invocation directly to the primary
instance's `connect_command_line` handler.

## 3. Implementation sketch

1. **`src/main.rs`:**
   - Replace `ApplicationFlags::HANDLES_OPEN` with
     `ApplicationFlags::HANDLES_COMMAND_LINE`.
   - Register `--compare` with `app.add_main_option(...)` (or parse `--compare`
     + two path arguments from `command_line.arguments()` inside
     `connect_command_line`).
     - Note: GLib's `OptionArg::FilenameArray` consumes all remaining args
       unless handled carefully; parsing `command_line.arguments()` directly
       after `add_main_option("compare", ..., OptionArg::None, ...)` or
       accepting `--compare <A> <B>` cleanly avoids swallowing unrelated flags
       and preserves exact `OsString` path bytes.
   - Resolve relative paths against `command_line.cwd()` (important for
     single-instance handoff when the second invocation runs from a different
     working directory!).
   - In `connect_command_line`:
     - If `--compare` was supplied with two valid paths: call
       `ui::window::open_compare(app, &left, &right)` and return `0`.
     - If `--compare` was supplied with missing/extra paths: write a usage
       error to `command_line.printerr(...)` and return non-zero.
     - Otherwise preserve existing positional file/folder handling by passing
       resolved paths to `ui::window::open_paths(app, &paths)` (or calling
       `ui::window::activate_window(app)` when empty).

2. **`src/ui/window.rs`:**
   - Add `pub fn open_compare(app: &adw::Application, left: &Path, right: &Path)`
     alongside `open_paths`.
   - Ensure the singleton `AppWindow` exists and is presented, then inspect
     metadata of `left` and `right`:
     - both directories → `window.open_folder_pair_compare(left, right)`
     - both files → `window.open_file_pair_compare(left, right)`
     - otherwise → show error dialog explaining both paths must be files or
       both must be folders.

3. **Docs & changelog (same change):**
   - Document `based --compare <A> <B>` in `README.md` and `docs/usage.md`.
   - Add an `[Unreleased]` bullet under `### Added` in `CHANGELOG.md`.

## 4. Verification checklist

- Launch with no args → behaves identically to today.
- Launch with positional file(s) and folder → behaves identically to today.
- Launch `based --compare dirA dirB` on a cold start → opens Folder Compare.
- Run `based --compare fileA fileB` while Based is already running (from a
  different `cwd`) → forwards to the existing window, resolves relative paths
  against the *caller's* `cwd`, and opens Compare Files.
- Run `based --compare dirB dirA` when `dirA | dirB` is already open → focuses
  the existing tab instead of opening a duplicate.
- Run `based --compare fileA dirB` → refuses cleanly.
- Run `based --compare onlyOne` → prints usage error and exits non-zero.
- Full repo checks: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`,
  `cargo test --locked`, `cargo +1.92.0 check --locked`, `gtk_window_smoke`,
  and `./install.sh`.
