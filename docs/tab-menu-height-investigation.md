# Tab Header Context Menu Height Clipping: Issue & History Investigation Guide

## Issue Summary

When the tab bar was not overflowing (so the tab-switching jump list was
omitted), the tab header context menu (`tab_popover`, opened by right-clicking a
tab header or pressing `Alt+Menu`) opened shorter than its content and showed a
vertical scrollbar even with only 3–4 action rows.

### Observed Measurements

With three visible rows (**Copy file name**, **Copy full path**, **Open folder
in sidebar**) and one section separator on GTK 4.18 / X11:

- `tab_popover` internal `GtkScrolledWindow`: `h=108`, `upper=121`, `page=108`,
  `vscrollbar-policy=Automatic`, `propagate-natural-height=true`,
  `min-content-height=-1`
- `tab_popover`: allocated `h=120`, measured `nat=(58, 135)`
- A freshly constructed `gtk::PopoverMenu::from_model(...)` with the exact same
  menu model produced the exact same measurements (`sw: h=108, upper=121`,
  `h=120, nat=(58, 135)`).

The 13 px shortfall (`121 - 108`) matched the section separator's height
(`margin-top: 6px; margin-bottom: 6px; min-height: 1px`).

### Fix Applied (commit `79a8f78`)

- Pin `tab_popover`'s internal `GtkScrolledWindow` `min_content_height` to
  `vadjustment.upper()` when the overflow switcher is omitted, re-presenting
  the popover on `glib::idle_add_local_once` after `popup()` so reopening the
  same menu (where `notify::upper` does not fire again) still sizes correctly.
- Reset `min_content_height` to `-1` before each `popup()` so smaller menus and
  the overflow switcher are unaffected.
- Pass `show_open_folder` explicitly to `menus::build_tab_menu` instead of
  relying on `hidden-when: action-disabled`.
- Added a regression assertion in `src/ui/window/tests.rs` verifying
  `vadj.upper() <= vadj.page_size() + 0.5` on both the first open and a
  reopen.

---

## Investigating How Long the Issue Was Present

Because even a brand-new `gtk::PopoverMenu::from_model` reproduced the bug, the
clipping can come from either (a) a repo change (CSS, menu structure, popover
parenting, or a GTK crate bump) or (b) GTK 4.18 itself. Use the steps below to
pinpoint the origin quickly.

### 1. Narrow the History by File and Keyword

Start by inspecting commits that touched the tab menu, popover setup, menu
styling, or dependency versions:

```sh
git log --oneline -- \
  src/ui/window.rs \
  src/ui/window/menus.rs \
  src/ui/mod.rs \
  assets/based.css

git log --oneline -S "tab_popover"
git log --oneline --grep="popover\|separator\|tab.*menu"
```

Pay particular attention to commits that:
- introduced `tab_popover` or changed its parent widget (`toolbar_view`);
- added `menus::build_tab_menu` sections/separators (e.g., **Open folder in
  sidebar** or **Close other saved tabs**);
- changed `popover.menu`, `separator`, or `modelbutton` rules in
  `assets/based.css`;
- bumped `gtk4` / `libadwaita` in `Cargo.lock` (similar to the menu-model swap
  glitch previously noted in commit `dafb2b8`).

### 2. Run a Minimal Regression Probe on Candidate Commits

The pre-fix test suite did not assert `vadj.upper() <= vadj.page_size() + 0.5`
on `tab_popover`. To test any historical commit without changing the commit
itself, apply a temporary patch (or cherry-pick only the assertion in
`tab_menu_scenario` from `79a8f78` onto the checked-out commit) that checks:

```rust
for w in widgets(window.tab_popover.upcast_ref()) {
    if let Ok(sw) = w.downcast::<gtk::ScrolledWindow>() {
        let vadj = sw.vadjustment();
        assert!(vadj.upper() <= vadj.page_size() + 0.5);
    }
}
```

Then run only the `tabs` smoke group for a fast (~15 s) pass/fail signal:

```sh
BASED_GTK_SMOKE_GROUP=tabs GDK_BACKEND=x11 NO_AT_BRIDGE=1 \
  dbus-run-session -- cargo test --locked gtk_window_smoke -- --ignored
```

> If a historical commit predates `BASED_GTK_SMOKE_GROUP`, run the full
> `gtk_window_smoke` test or temporarily call only `tab_menu_scenario`.

### 3. Bisect Between a Known-Good and Known-Bad Commit

1. Pick `BAD = 79a8f78~1` (the commit immediately before the fix).
2. Test the earliest commit that has the current multi-section `tab_popover`
   (found in step 1):
   - **If that earliest commit fails too:** the clipping has likely been present
     since the menu first gained multiple sections / separators on GTK 4.18
     (or since the system upgraded to GTK 4.18). Confirm by checking the system
     GTK version history (`/var/log/dpkg.log*` or `apt history`).
   - **If an earlier commit passes:** run `git bisect` with a helper script that
     applies the temporary assertion (and resets it with `git checkout -- .`
     before returning the exit code):

```sh
git bisect start 79a8f78~1 <known-good-commit>
git bisect run /path/to/check-tab-menu-height.sh
# When finished:
git bisect reset
```

Use exit code `125` (`git bisect skip`) if a commit fails to build or the
assertion patch does not apply cleanly.

### 4. Separate Repo Cause from GTK Toolkit Cause

Once you have the first failing commit (or confirm the earliest commit fails):

- **If `git bisect` lands on a `assets/based.css` or `menus.rs` commit:**
  check whether reverting just that CSS rule / menu structure restores
  `vadj.upper() <= vadj.page_size() + 0.5` on GTK 4.18.
- **If it reproduces even with an unstyled `gtk::PopoverMenu::from_model`
  (no `based-menu-popover` class):** it is an upstream GTK 4.18
  `GtkPopoverMenu` measurement bug triggered whenever the menu contains
  sections/separators; keep the workaround until testing confirms a newer GTK
  release fixes it.

---

## Investigation Results (2026-12-19)

- **First bad commit:** `50d6217` (`Show full tab menu on title right-click
  and scroll active tab into view on startup`). `git bisect` between
  `a1dd2a7` (known good) and `79a8f78~1` (known bad) with the temporary
  `vadj.upper() <= vadj.page_size() + 0.5` assertion in
  `tab_menu_scenario` landed here.
- **Not a system GTK upgrade:** `libgtk-4-1` has been `4.18.6+ds-2` since
  2026-11-04. The initial release (`a1dd2a7`) passes the probe on the same
  GTK build (`upper=166, page=166`).
- **Isolated cause inside `50d6217`:** reverting only
  `tab_popover.set_parent(&toolbar_view)` (and its destroy hook) back to
  `tab_area` makes the probe pass. Removing the `based-menu-popover` CSS class
  does not fix it, and the menu model is unchanged from before the commit.
- **Measured difference:** with `tab_area` as parent, the popover's internal
  `GtkScrolledWindow` is allocated `h=166` (`upper=166, page=166`); with
  `toolbar_view` as parent it measures the same natural height (`166`) but is
  only allocated `h=140` (`upper=166, page=140`), exactly 26 px short — two
  section separators at 13 px each. The popover itself measures natural
  height `180` but is allocated `152`.
- **Parent pattern:** parenting to `tab_area` (a `GtkBox`), `title_box`
  (`GtkBox`), or `tab_bar` passes; parenting to `toolbar_view`,
  `toast_overlay`, or `paned` fails. These failing parents do not use a
  `GtkLayoutManager` for child allocation, while GTK 4.18 relies on the parent
  layout manager's allocation pass to re-present a popover after its menu
  model/sections finish populating asynchronously. Moving the popover's parent
  out of a layout-manager-backed widget in `50d6217` therefore exposed the
  GTK sizing behavior.
- **Implication:** this is a repo-triggered GTK interaction, not an unavoidable
  unstyled `GtkPopoverMenu` bug. Besides the `min_content_height` workaround in
  `79a8f78`, parenting `tab_popover` to a layout-manager-backed widget (such as
  `tab_area`, or a dedicated `GtkBox` wrapper) should avoid the shortfall at
  its source.
- **Regression-test note:** the current `title_menu_scenario` regression test
  failed once on a cold run at `context_menu_model_button(..., "Copy file
  name").unwrap()` after the popover was reopened, then passed on rerun. It may
  need to wait for the model buttons to become mapped after `visible`.

## Follow-up Implemented

- Reparented `tab_popover` to `window_overlay` and removed the
  `min_content_height` autosize workaround and its idle re-`present()` path.
- Updated the title-menu regression test to wait for the model buttons to be
  mapped after both first open and reopen.
- Applied the same layout-manager parent rule to the other audited
  `GtkScrolledWindow`-parented popovers:
  - `ProcessLogView` wraps its scroller in a `GtkBox` and parents its read-only
    context menus to that box.
  - Markdown Preview and Diff Mode parent their read-only context menus to
    their root `GtkBox`.
  - The Folder Sidebar item popover parent is now the panel's root `GtkBox`,
    with its pointing rectangle translated from scroller coordinates.
