# Spelling follow-ups (handoff)

This note collects the remaining non-blocking follow-ups for the on-demand
context-menu spell-check feature. The feature is implemented and documented in
`docs/design.md`, `docs/usage.md` and `docs/development.md`; the main code lives
in `src/core/spelling.rs`, `src/ui/spelling.rs`,
`src/ui/app_dialog/behavior_tab.rs`, `src/ui/window/tab.rs`,
`src/ui/window/editing.rs` and `src/ui/window/menus.rs`.

**Out of scope by product decision:** adding `Add to Dictionary` / `Ignore`
actions, inline squiggles or background checking. Do not treat those as
missing pieces of this work.

## 1. Smoke tests depend on an installed English dictionary

**Where:** `src/ui/window/tests.rs` (`spelling_scenario` and
`spelling_language_picker_scenario`), `.github/workflows/ci.yml`,
`docs/development.md`.

`spelling_scenario` enables `en_US` and expects `teh` to offer `the`;
`spelling_language_picker_scenario` expects at least one installed dictionary
and picks the language with the longest display name. CI installs
`hunspell-en-us` so the suite passes there, but a local `cargo test gtk_window_smoke
-- --ignored` without any dictionary packages fails, and future dictionary
packages could change suggestion ordering. Making the spelling scenarios skip
gracefully when no suitable dictionary is present (or choosing an installed
language and a suggestion driven by its actual results) would make local runs
friendlier while keeping CI coverage.

**Acceptance:** the smoke suite behaves clearly with and without dictionaries
installed, while CI still asserts real suggestion and picker behavior.

## 2. libspelling Rust crate vs. system library version skew

**Where:** `Cargo.toml`, `Cargo.lock`, `install.sh`, `README.md`,
`docs/design.md`.

The app uses the `libspelling` Rust crate `0.5.0` (needed for gtk-rs 0.11)
against Debian 13's `libspelling-1` `0.4.8` library. Only the stable checker,
provider and language APIs are used and the current build/runtime works, but
the crate targets a newer libspelling series upstream, so a future crate update
could reference symbols absent from the distribution's `0.4.x` library.
`install.sh` currently requires `libspelling-1 >= 0.4`. Keep the dependency
version pinned deliberately when updating, check upstream release notes before
bumping it, and verify a Debian 13 build/runtime smoke test.

**Acceptance:** dependency updates are reviewed against the documented system
library floor and work on the reference Debian 13 environment.

## 3. Popover width is character-capped, not display-clamped

**Where:** `src/ui/app_dialog/behavior_tab.rs`
(`SPELL_LANGUAGE_POPOVER_MAX_CHARS = 48`, `SPELL_LANGUAGE_ROW_MAX_CHARS = 24`
and the custom ComboRow factories).

The popover label cap fits the longest currently observed descriptor
(40 characters), and the inline value cap keeps the row's title and subtitle
clear. The cap is based on character count rather than monitor/window width, so
a very narrow display or unusually long future dictionary name could still make
the popover too wide. A future polish could clamp the popover content width to
available display space, similar to the vertical sizing helpers in
`src/ui/mod.rs` (`popover_max_list_height_from_metrics`), while keeping labels
ellipsized if needed.

**Acceptance:** the picker remains on-screen on narrow windows/displays without
regressing full-name display for ordinary dictionaries.

## 4. Tooltip behavior is verified without rendering an actual tooltip

**Where:** `src/ui/window/tests.rs` (`spelling_language_picker_scenario`) and
`src/ui/mod.rs` (`ellipsized_tooltip_text`,
`suppress_query_tooltip_while_popover_open`).

The smoke test verifies the ellipsized predicate, that the pointer target over
the displayed value is the ComboRow `.suffixes` container carrying the tooltip,
and that tooltip eligibility is suppressed while the popover is open. It does
not simulate a real pointer hover and inspect the rendered tooltip window text.
If stronger coverage is wanted, add a display-dependent test that triggers the
tooltip query and checks the shown text, while keeping timing stable under
Xvfb.

**Acceptance:** hover-rendered tooltip coverage is added without flakiness, or
the current predicate/target coverage is accepted as sufficient.

## 5. Optional: trim or group internal Enchant variant entries

**Where:** `src/ui/spelling.rs` (`languages`) and
`src/ui/app_dialog/behavior_tab.rs`.

A filter field is now available in the language popover, which makes long
dictionary lists workable. The provider can still expose internal-looking
entries such as `English (VARIANT_0)` or `English (Australia, WO_ACCENTS)`
alongside ordinary names. If the list remains too noisy on systems with many
dictionaries, consider grouping entries by `Language::group()` or filtering
known internal variant naming patterns. Be careful not to hide legitimate
installed dictionaries or break saved language codes.

**Acceptance:** the list is easier to scan without losing valid dictionary
choices; saved language selection and filtering continue to work.

## 6. Minor edge case: dictionary installed while Based is running

**Where:** `src/ui/spelling.rs` (`Speller::suggestions` uses an `unavailable`
flag until `set_language` changes).

If a selected language's dictionary is missing when first requested, the
speller remembers it as unavailable for that language selection. Installing the
dictionary while Based is still running will not revive suggestions until the
language is changed/reselected or Based is restarted. This is low-impact, but
worth revisiting if dictionary installation is documented as a live workflow.

**Acceptance:** behavior is either documented or the speller retries when the
Behavior dialog is reopened with a now-available dictionary.

## Verification commands

```sh
cargo fmt --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
cargo +1.92.0 check --locked
GDK_BACKEND=x11 NO_AT_BRIDGE=1 dbus-run-session -- \
  cargo test --locked gtk_window_smoke -- --ignored
```
