# Agent Notes

`Based` (`based`) is a single-window, tabbed Linux desktop editor for UTF-8
plaintext and Markdown with a per-tab baseline-comparison Diff Mode and an
optional folder-scoped File Explorer. It is built with Rust 2024, GTK 4.18+,
libadwaita 1.7+ and GtkSourceView 5.16+.

Read these first:

- `README.md` for the project overview and user-facing quick start.
- `docs/design.md` for architecture and invariants.
- `docs/usage.md` for exact user-visible behaviour and strings.
- `docs/development.md` for the module map and test/CI notes.

## Commands

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo +1.92.0 check --locked
cargo test --locked gtk_window_smoke -- --ignored
```

The smoke test needs a display. CI runs it under Xvfb with a DBus session. On a
ChromeOS/Sommelier host whose Wayland bridge drops the display, force X11:

```sh
GDK_BACKEND=x11 NO_AT_BRIDGE=1 dbus-run-session -- \
  cargo test --locked gtk_window_smoke -- --ignored
```

After completing a set of changes, run `./install.sh` so the user can test the
installed binary and desktop icon before approving a commit.

Day-to-day builds use the default release profile with thin LTO. Apply the
fat-LTO, stripped production overrides in `docs/development.md` only for an
explicit distribution or release build.

## Commit reports

After every successful Git commit you create, include a three-line, 5–7–5
haiku about the change in your reply to the user. Keep it out of the commit
message.

## Invariants

- The live file is the source of truth. A baseline is disposable and never the
  only copy of a document.
- Accepting every hunk, in any order, must leave the baseline byte-identical to
  the live text. The property test in `core/diff.rs` protects this.
- Documents are plain text. No language or syntax highlighting is attached to
  editor or diff buffers.
- Literal tabs are document content. Loading and inserting text preserves them;
  indentation commands never silently convert tabs to spaces or vice versa.
- Atomic writes must never touch the destination when the temporary write fails.
  Only a rejected live-file or ordinary state-file rename may fall back to a
  direct write. Baseline files and directories are private; baseline writes
  never fall back to a direct write. Rename or Move must not replace a live
  destination, and Link or Copy must not replace an existing baseline.
- The 16 MiB limit applies to open, reload, save and baselines.
- Single-window, tabbed model: `AppWindow` is a singleton owning an
  `adw::TabBar` + `adw::TabView` of `DocumentTab` instances.
- Per-tab Diff Mode: `DiffPage` is instantiated lazily on first Diff Mode entry
  per tab. Diff Mode disables Save As and Rename or Move on that tab; New File
  and Open File remain enabled because they open tabs.
- A canonical document path is open in at most one tab. Opening it from another
  tab focuses the existing tab; re-opening it while it is already the active
  tab reloads it from disk after confirming unsaved changes. Update workspace
  path ownership only through `AppWindow::sync_tab_path` / `sync_tab_paths`
  (backed by checked `TabWorkspace::set_path` / transactional `set_paths`),
  prechecking ownership before mutating `Document`.
- Window action enablement is derived from `core::workspace::TabCapabilities`
  (via `DocumentTab::capabilities()`) and refreshed through
  `AppWindow::reconcile_tab_chrome`. Keep `update_title_for`,
  `update_diff_button` and `update_file_actions` free of cross-cutting side
  effects.
- Optional File Explorer: hidden by default until toggled (`Ctrl+B`) or a
  folder is opened (`Ctrl+Shift+O` or CLI directory argument); loads
  subdirectories lazily on expansion.
- Folder Sidebar rows use selection shading as their only keyboard-focus cue:
  a focused row never gets a blue focus outline, shading appears only while
  the tree has focus, and Tab or Shift+Tab leaves the tree while remembering
  the focused row. Hover shading and checkmark-mode outlines are separate.
- Run Script requires explicit confirmation before unsandboxed execution,
  unless the exact named preset was previously trusted in that confirmation
  (and still matches its saved params and the trusted content hash of the
  script and its declared dependencies).
  Its bubblewrap modes restrict filesystem writes, not access to secrets,
  networking or desktop services.
- Do not add GUI tooltips without express permission from the developer.
- Do not add accessibility features for visually-impaired users at this time.
- Dialogs and forms follow the shared UI and keyboard navigation conventions
  in `docs/development.md` → UI & Keyboard Conventions (`Tab`/`Shift+Tab` for
  field order, `Up`/`Down` row traversal without trapping in spin/slider
  controls, `Ctrl+Up`/`Ctrl+Down` pane scrolling, `Ctrl+Tab`/`Ctrl+PageUp`/
  `Ctrl+PageDown` tab switching, `disable_scroll_wheel`, `restrict_int_input`,
  and `set_focus_visible(true)` on programmatic focus moves).
- User-visible labels and messages are documented in `docs/usage.md`. Update the
  docs in the same change as behavioural code.
- User-visible behaviour also gets one bullet under `## [Unreleased]` in
  `CHANGELOG.md`, in the same change, filed under `### Added`, `### Changed` or
  `### Fixed`. The release procedure only renames, dates and verifies those
  entries; internal refactors, tests and doc reshuffles need no entry.
- Compatibility/migration code is out of scope: this is a greenfield 1.x
  project. Prefer removing obsolete code to keeping compatibility paths.

## Layout

The `core/` modules are GTK-free and unit-tested headlessly (including
`core/explorer.rs`). The `ui/` modules own GTK widgets and callbacks (including
`ui/explorer.rs` and `ui/window/tab.rs`). `ui/window.rs` owns the singleton
`AppWindow` and delegates editing, file actions, Diff Mode, menus, search and
status logic to its submodules. See `docs/development.md` for the full map.

## Release checks

- Before any release work, read and follow `docs/releasing.md` in full; the
  checklist below is not a substitute. The SOP covers preflight, version and
  date updates, release notes, `gh` authentication, tagging and publishing.
  Remote operations (push, tag, GitHub release) require explicit user approval.
- `cargo fmt --check`, clippy, unit tests, the smoke test and the 1.92 check are
  green.
- Version and release date agree in `Cargo.toml`, `CHANGELOG.md` and
  `src/ui/about_dialog.rs`.
- The application ID is `io.github.AverniteDF.Based` in `src/main.rs` and the
  desktop-file/icon names match it.
- Distribution builds use the size profile in `docs/development.md` → Production
  builds (`strip`, fat LTO, one codegen unit); day-to-day builds stay on the
  default thin LTO.
- `target/` must not be committed.
