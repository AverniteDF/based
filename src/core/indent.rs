//! Indentation editing, free of any toolkit types.
//!
//! A line's ASCII space or tab prefix determines its indentation style.
//! Mixed prefixes are ambiguous and are never rewritten by these commands.

use std::ops::RangeInclusive;

use super::{textlines, whitespace};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentStyle {
    Spaces,
    Tabs,
}

impl IndentStyle {
    pub fn setting(self) -> &'static str {
        match self {
            Self::Spaces => "space",
            Self::Tabs => "tab",
        }
    }

    pub fn from_setting(value: &str) -> Option<Self> {
        match value {
            "space" => Some(Self::Spaces),
            "tab" => Some(Self::Tabs),
            _ => None,
        }
    }

    pub fn step(self, spaces: usize) -> usize {
        match self {
            Self::Spaces => spaces,
            Self::Tabs => 1,
        }
    }

    pub fn unit(self) -> &'static str {
        match self {
            Self::Spaces => " ",
            Self::Tabs => "\t",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentOperation {
    AddSpace,
    AddSpaceSkipEmpty,
    RemoveSpace,
    RemoveSpaceSkipEmpty,
    IncreaseIncludeEmpty,
    DecreaseNoFlattening,
    Double,
    Halve,
}

impl IndentOperation {
    /// Toast shown when a scaling operation finds no indentation.
    pub fn nothing_message(self) -> Option<&'static str> {
        match self {
            IndentOperation::Double => Some("No indentation to double"),
            IndentOperation::Halve => Some("No indentation to halve"),
            _ => None,
        }
    }

    /// The new indentation count for a line, or `None` when
    /// the line does not change.
    fn changed(self, old: usize, step: usize) -> Option<usize> {
        match self {
            IndentOperation::AddSpace
            | IndentOperation::AddSpaceSkipEmpty
            | IndentOperation::IncreaseIncludeEmpty => Some(old + step),
            IndentOperation::RemoveSpace
            | IndentOperation::RemoveSpaceSkipEmpty
            | IndentOperation::DecreaseNoFlattening => old.checked_sub(step),
            IndentOperation::Double => (old > 0).then_some(old * 2),
            IndentOperation::Halve => (old > 0).then_some(old / 2),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndentError {
    /// Every target line has zero indentation.
    NothingToScale,
    /// Halving is impossible: the first odd prefix is on `line` (1-based).
    OddIndent {
        line: usize,
        style: IndentStyle,
    },
    MixedIndent {
        line: usize,
    },
    /// A space-only operation encountered a tab-indented line (1-based).
    TabIndent {
        line: usize,
    },
}

impl IndentError {
    /// The toast text for this error.
    pub fn message(self, operation: IndentOperation) -> String {
        match self {
            IndentError::NothingToScale => {
                operation.nothing_message().unwrap_or_default().to_string()
            }
            IndentError::OddIndent { line, style } => {
                let units = match style {
                    IndentStyle::Spaces => "spaces",
                    IndentStyle::Tabs => "tabs",
                };
                format!(
                    "Cannot halve indentation: line {line} has an odd number of leading {units}"
                )
            }
            IndentError::MixedIndent { line } => {
                format!("Cannot edit indentation: line {line} starts with both spaces and tabs")
            }
            IndentError::TabIndent { line } => {
                let action = match operation {
                    IndentOperation::AddSpace | IndentOperation::AddSpaceSkipEmpty => "add space",
                    IndentOperation::RemoveSpace | IndentOperation::RemoveSpaceSkipEmpty => {
                        "remove space"
                    }
                    _ => "edit indentation",
                };
                format!("Cannot {action}: line {line} starts with tabs")
            }
        }
    }
}

/// One line whose indentation changes. `line` is 0-based; `old` and `new` are
/// counts of the same leading indentation character.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndentChange {
    pub line: usize,
    pub old: usize,
    pub new: usize,
    pub style: IndentStyle,
}

fn prefix_style(
    prefix: &[u8],
    default: IndentStyle,
    line: usize,
) -> Result<IndentStyle, IndentError> {
    let Some((&first, rest)) = prefix.split_first() else {
        return Ok(default);
    };
    if rest.iter().any(|&byte| byte != first) {
        return Err(IndentError::MixedIndent { line: line + 1 });
    }
    Ok(if first == b'\t' {
        IndentStyle::Tabs
    } else {
        IndentStyle::Spaces
    })
}

/// Work out the indentation changes for `operation`. `lines` is a 0-based,
/// inclusive range of target lines, or `None` for the whole text. Only lines
/// that actually change are returned.
///
/// The default style applies only to lines without indentation.
pub fn plan(
    text: &str,
    operation: IndentOperation,
    lines: Option<RangeInclusive<usize>>,
    default: IndentStyle,
    spaces_per_indent: usize,
) -> Result<Vec<IndentChange>, IndentError> {
    let skip_empty = matches!(
        operation,
        IndentOperation::AddSpaceSkipEmpty | IndentOperation::RemoveSpaceSkipEmpty
    );
    let strict_decrease = matches!(
        operation,
        IndentOperation::DecreaseNoFlattening
            | IndentOperation::RemoveSpace
            | IndentOperation::RemoveSpaceSkipEmpty
    );
    let space_only = matches!(
        operation,
        IndentOperation::AddSpace
            | IndentOperation::AddSpaceSkipEmpty
            | IndentOperation::RemoveSpace
            | IndentOperation::RemoveSpaceSkipEmpty
    );
    let mut changes = Vec::new();
    let mut blocked = false;
    let targets = textlines::iter_all(text)
        .enumerate()
        .filter(|(index, _)| lines.as_ref().is_none_or(|range| range.contains(index)));
    for (line, raw) in targets {
        let content = textlines::content(raw);
        // Only the synthetic line after a final break is ignored by strict Decrease / Remove Space.
        // AddSpaceSkipEmpty and RemoveSpaceSkipEmpty also skip truly empty lines.
        if (strict_decrease && raw.is_empty() && !text.is_empty())
            || (skip_empty && content.is_empty())
        {
            continue;
        }
        let old = whitespace::leading_len(content);
        let default_style = if space_only {
            IndentStyle::Spaces
        } else {
            default
        };
        let style = prefix_style(&content.as_bytes()[..old], default_style, line)?;
        if space_only && style == IndentStyle::Tabs {
            return Err(IndentError::TabIndent { line: line + 1 });
        }
        let step = if space_only {
            1
        } else {
            style.step(spaces_per_indent)
        };
        if strict_decrease && old < step {
            blocked = true;
        }
        if operation == IndentOperation::Halve && !old.is_multiple_of(2) {
            return Err(IndentError::OddIndent {
                line: line + 1,
                style,
            });
        }
        if let Some(new) = operation.changed(old, step) {
            changes.push(IndentChange {
                line,
                old,
                new,
                style,
            });
        }
    }
    if blocked {
        changes.clear();
    }
    if changes.is_empty() && operation.nothing_message().is_some() {
        return Err(IndentError::NothingToScale);
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply a plan to text, the way the window applies it to the buffer.
    fn apply(text: &str, changes: &[IndentChange]) -> String {
        let mut out = String::new();
        for (index, line) in textlines::split_all(text).into_iter().enumerate() {
            match changes.iter().find(|c| c.line == index) {
                Some(change) => {
                    out.push_str(&change.style.unit().repeat(change.new));
                    out.push_str(&line[change.old..]);
                }
                None => out.push_str(line),
            }
        }
        out
    }

    fn run(text: &str, operation: IndentOperation, lines: Option<RangeInclusive<usize>>) -> String {
        apply(text, &plan(text, operation, lines).unwrap())
    }

    fn plan(
        text: &str,
        operation: IndentOperation,
        lines: Option<RangeInclusive<usize>>,
    ) -> Result<Vec<IndentChange>, IndentError> {
        super::plan(text, operation, lines, IndentStyle::Spaces, 1)
    }

    #[test]
    fn increase_include_empty_adds_to_every_target_line() {
        assert_eq!(
            run("a\n  b\n", IndentOperation::IncreaseIncludeEmpty, None),
            " a\n   b\n "
        );
        assert_eq!(
            run("a\n  b", IndentOperation::IncreaseIncludeEmpty, None),
            " a\n   b"
        );
    }

    #[test]
    fn strict_decrease_ignores_the_terminating_line() {
        assert_eq!(
            run(" a\n   b\n", IndentOperation::DecreaseNoFlattening, None),
            "a\n  b\n"
        );
        assert_eq!(
            run(" a\n   b", IndentOperation::DecreaseNoFlattening, None),
            "a\n  b"
        );
        assert_eq!(
            run(" a\r\n b\r\n", IndentOperation::DecreaseNoFlattening, None),
            "a\r\nb\r\n"
        );
        assert_eq!(
            run(
                " a\u{2029} b\u{2029}",
                IndentOperation::DecreaseNoFlattening,
                None
            ),
            "a\u{2029}b\u{2029}"
        );
    }

    #[test]
    fn strict_decrease_fails_silently_on_any_zero_indent_line() {
        assert_eq!(
            plan("a\n  b\n", IndentOperation::DecreaseNoFlattening, None),
            Ok(Vec::new())
        );
        // The terminating line is ignored, but a deliberate middle empty line
        // still participates and blocks the operation.
        assert_eq!(
            plan("  a\n\n  b\n", IndentOperation::DecreaseNoFlattening, None),
            Ok(Vec::new())
        );
        // With only indented lines, the terminating line is no obstacle.
        assert_eq!(
            plan("  a\n", IndentOperation::DecreaseNoFlattening, None),
            Ok(vec![IndentChange {
                line: 0,
                old: 2,
                new: 1,
                style: IndentStyle::Spaces
            }])
        );
        // A selection that includes only the terminating empty line does
        // nothing because that line is ignored.
        assert_eq!(
            plan(" a\n", IndentOperation::DecreaseNoFlattening, Some(1..=1)),
            Ok(Vec::new())
        );
        // A selection containing an unindented non-empty line fails silently.
        assert_eq!(
            plan(
                " a\nb\n c\n",
                IndentOperation::DecreaseNoFlattening,
                Some(0..=1)
            ),
            Ok(Vec::new())
        );
    }

    #[test]
    fn strict_decrease_works_across_selected_indented_lines() {
        assert_eq!(
            run(
                " a\n b\n c\n",
                IndentOperation::DecreaseNoFlattening,
                Some(1..=2)
            ),
            " a\nb\nc\n"
        );
    }

    #[test]
    fn increase_never_fails() {
        assert_eq!(
            plan("", IndentOperation::IncreaseIncludeEmpty, None),
            Ok(vec![IndentChange {
                line: 0,
                old: 0,
                new: 1,
                style: IndentStyle::Spaces
            }])
        );
        assert_eq!(
            plan("a\n", IndentOperation::IncreaseIncludeEmpty, None),
            Ok(vec![
                IndentChange {
                    line: 0,
                    old: 0,
                    new: 1,
                    style: IndentStyle::Spaces
                },
                IndentChange {
                    line: 1,
                    old: 0,
                    new: 1,
                    style: IndentStyle::Spaces
                }
            ])
        );
    }

    #[test]
    fn doubles_the_whole_text() {
        assert_eq!(
            run("a\n  b\n    c\n", IndentOperation::Double, None),
            "a\n    b\n        c\n"
        );
    }

    #[test]
    fn halves_the_whole_text() {
        assert_eq!(
            run("a\n    b\n  c\n", IndentOperation::Halve, None),
            "a\n  b\n c\n"
        );
    }

    #[test]
    fn selection_limits_the_target_lines() {
        // Odd indentation outside the range does not block halving.
        let text = " x\n  y\n    z\n   w\n";
        assert_eq!(
            run(text, IndentOperation::Halve, Some(1..=2)),
            " x\n y\n  z\n   w\n"
        );
        assert_eq!(
            run(text, IndentOperation::Double, Some(2..=2)),
            " x\n  y\n        z\n   w\n"
        );
        assert_eq!(
            run(text, IndentOperation::IncreaseIncludeEmpty, Some(1..=1)),
            " x\n   y\n    z\n   w\n"
        );
    }

    #[test]
    fn all_zero_indentation_aborts() {
        for operation in [IndentOperation::Double, IndentOperation::Halve] {
            assert_eq!(
                plan("a\nb\n", operation, None),
                Err(IndentError::NothingToScale)
            );
            assert_eq!(plan("", operation, None), Err(IndentError::NothingToScale));
        }
        assert_eq!(
            plan("a\n  b\n", IndentOperation::Double, Some(0..=0)),
            Err(IndentError::NothingToScale)
        );
        assert_eq!(
            plan("a\n  b\n", IndentOperation::Halve, Some(0..=0)),
            Err(IndentError::NothingToScale)
        );
    }

    #[test]
    fn halve_reports_first_odd_line_one_based() {
        assert_eq!(
            plan("  a\n   b\n c\n", IndentOperation::Halve, None),
            Err(IndentError::OddIndent {
                line: 2,
                style: IndentStyle::Spaces
            })
        );
        assert_eq!(
            IndentError::OddIndent {
                line: 2,
                style: IndentStyle::Spaces
            }
            .message(IndentOperation::Halve),
            "Cannot halve indentation: line 2 has an odd number of leading spaces"
        );
        assert_eq!(
            IndentError::NothingToScale.message(IndentOperation::Double),
            "No indentation to double"
        );
        assert_eq!(
            IndentError::NothingToScale.message(IndentOperation::Halve),
            "No indentation to halve"
        );
    }

    #[test]
    fn whitespace_only_lines_count_literally() {
        // A whitespace-only line with an odd number of spaces blocks Halve.
        assert_eq!(
            plan("    a\n   \n", IndentOperation::Halve, None),
            Err(IndentError::OddIndent {
                line: 2,
                style: IndentStyle::Spaces
            })
        );
        // An empty line is zero indentation and is left alone.
        assert_eq!(
            run("  a\n\n  b\n", IndentOperation::Double, None),
            "    a\n\n    b\n"
        );
        // Whitespace-only lines with an even count are scaled.
        assert_eq!(run("  \n", IndentOperation::Double, None), "    \n");
        assert_eq!(run("    \n", IndentOperation::Halve, None), "  \n");
    }

    #[test]
    fn crlf_and_trailing_line_are_handled() {
        assert_eq!(
            run("  a\r\n  b\r\n", IndentOperation::Double, None),
            "    a\r\n    b\r\n"
        );
        // The empty last line (after a trailing break) is a zero-indent line.
        let changes = plan("  a\n", IndentOperation::Double, Some(0..=1)).unwrap();
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn every_gtk_line_break_splits_target_lines() {
        for (text, expected) in [
            ("  a\r  b\r", "    a\r    b\r"),
            ("  a\u{2029}  b\u{2029}", "    a\u{2029}    b\u{2029}"),
        ] {
            assert_eq!(run(text, IndentOperation::Double, None), expected);
        }
        // The line after a trailing break is empty and has no indentation.
        assert_eq!(run("  a\r", IndentOperation::Double, None), "    a\r");
        assert_eq!(
            plan("  a\r", IndentOperation::Double, Some(1..=1)),
            Err(IndentError::NothingToScale)
        );
    }

    #[test]
    fn only_changing_lines_are_reported() {
        let changes = plan("a\n  b\n", IndentOperation::Double, None).unwrap();
        assert_eq!(
            changes,
            vec![IndentChange {
                line: 1,
                old: 2,
                new: 4,
                style: IndentStyle::Spaces
            }]
        );
    }

    #[test]
    fn halve_then_double_roundtrips_even_indentation() {
        let text = "a\n    b\n        c\n  d\n";
        let halved = run(text, IndentOperation::Halve, None);
        assert_eq!(run(&halved, IndentOperation::Double, None), text);
    }

    #[test]
    fn tabs_and_spaces_keep_their_own_style() {
        use IndentOperation::*;
        let text = "\té\t猫\r\n  prose\r\nplain";
        assert_eq!(run(text, Double, None), "\t\té\t猫\r\n    prose\r\nplain");
        assert_eq!(
            run(text, IncreaseIncludeEmpty, None),
            "\t\té\t猫\r\n   prose\r\n plain"
        );
        assert_eq!(
            run(text, DecreaseNoFlattening, Some(0..=1)),
            "é\t猫\r\n prose\r\nplain"
        );
        assert_eq!(
            plan(text, Halve, None),
            Err(IndentError::OddIndent {
                line: 1,
                style: IndentStyle::Tabs
            })
        );
        assert_eq!(run("\t\tline\n", Halve, None), "\tline\n");
        let changes = super::plan(text, IncreaseIncludeEmpty, None, IndentStyle::Tabs, 1).unwrap();
        assert_eq!(apply(text, &changes), "\t\té\t猫\r\n   prose\r\n\tplain");
    }

    #[test]
    fn space_steps_and_tab_steps_are_independent() {
        use IndentOperation::*;
        let text = "  one\n\ttwo\n three\n";
        let step = |operation| super::plan(text, operation, None, IndentStyle::Spaces, 2).unwrap();
        assert_eq!(
            apply(text, &step(IncreaseIncludeEmpty)),
            "    one\n\t\ttwo\n   three\n  "
        );
        assert!(step(DecreaseNoFlattening).is_empty());
        let evenly_indented = "  one\n\ttwo\n  three\n";
        let decreased = super::plan(
            evenly_indented,
            DecreaseNoFlattening,
            None,
            IndentStyle::Spaces,
            2,
        )
        .unwrap();
        assert_eq!(apply(evenly_indented, &decreased), "one\ntwo\nthree\n");
    }

    #[test]
    fn mixed_prefix_refuses_the_whole_command() {
        use IndentOperation::*;
        for operation in [IncreaseIncludeEmpty, DecreaseNoFlattening, Double, Halve] {
            assert_eq!(
                plan("\t\tone\n \ttwo", operation, None),
                Err(IndentError::MixedIndent { line: 2 })
            );
        }
        for operation in [AddSpace, RemoveSpace] {
            assert_eq!(
                plan("  one\n \ttwo", operation, None),
                Err(IndentError::MixedIndent { line: 2 })
            );
        }
        assert_eq!(
            run("\t\tone\n \ttwo", Double, Some(0..=0)),
            "\t\t\t\tone\n \ttwo"
        );
    }

    #[test]
    fn add_and_remove_space_always_use_one_space() {
        use IndentOperation::*;
        let text = "a\n  b\n";
        let added = super::plan(text, AddSpace, None, IndentStyle::Tabs, 4).unwrap();
        assert_eq!(apply(text, &added), " a\n   b\n ");

        let removed = super::plan(" a\n   b\n", RemoveSpace, None, IndentStyle::Tabs, 4).unwrap();
        assert_eq!(apply(" a\n   b\n", &removed), "a\n  b\n");

        // Remove Space silently does nothing when any participating line has no leading space.
        assert!(
            super::plan("a\n  b\n", RemoveSpace, None, IndentStyle::Spaces, 4)
                .unwrap()
                .is_empty()
        );
        assert!(
            super::plan("  a\n\n  b\n", RemoveSpace, None, IndentStyle::Spaces, 4)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn add_and_remove_space_refuse_tab_indented_lines() {
        use IndentOperation::*;
        for (operation, expected_msg) in [
            (AddSpace, "Cannot add space: line 2 starts with tabs"),
            (
                AddSpaceSkipEmpty,
                "Cannot add space: line 2 starts with tabs",
            ),
            (RemoveSpace, "Cannot remove space: line 2 starts with tabs"),
            (
                RemoveSpaceSkipEmpty,
                "Cannot remove space: line 2 starts with tabs",
            ),
        ] {
            let err =
                super::plan("  a\n\tb\n", operation, None, IndentStyle::Spaces, 2).unwrap_err();
            assert_eq!(err, IndentError::TabIndent { line: 2 });
            assert_eq!(err.message(operation), expected_msg);
        }
    }

    #[test]
    fn add_space_skip_empty_ignores_only_truly_empty_lines() {
        use IndentOperation::*;
        let added =
            super::plan("a\n\n  b\n", AddSpaceSkipEmpty, None, IndentStyle::Tabs, 4).unwrap();
        assert_eq!(apply("a\n\n  b\n", &added), " a\n\n   b\n");

        // Whitespace-only lines with leading spaces still gain one space.
        let ws = super::plan(
            "a\n   \nb\n",
            AddSpaceSkipEmpty,
            None,
            IndentStyle::Spaces,
            4,
        )
        .unwrap();
        assert_eq!(apply("a\n   \nb\n", &ws), " a\n    \n b\n");

        // Tab-indented lines after an empty line still report the 1-based line number.
        let err = super::plan(
            "a\n\n\tb\n",
            AddSpaceSkipEmpty,
            None,
            IndentStyle::Spaces,
            2,
        )
        .unwrap_err();
        assert_eq!(err, IndentError::TabIndent { line: 3 });

        // Mixed indentation still fails.
        let err = super::plan(
            "a\n\n \tb\n",
            AddSpaceSkipEmpty,
            None,
            IndentStyle::Spaces,
            2,
        )
        .unwrap_err();
        assert_eq!(err, IndentError::MixedIndent { line: 3 });

        // Only truly empty lines is a no-op.
        assert!(
            super::plan("\n\n", AddSpaceSkipEmpty, None, IndentStyle::Spaces, 4)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn remove_space_skip_empty_ignores_only_truly_empty_lines() {
        use IndentOperation::*;
        let removed = super::plan(
            " a\n\n   b\n",
            RemoveSpaceSkipEmpty,
            None,
            IndentStyle::Tabs,
            4,
        )
        .unwrap();
        assert_eq!(apply(" a\n\n   b\n", &removed), "a\n\n  b\n");

        // Unindented non-empty lines still block the operation.
        assert!(
            super::plan(
                " a\n\nb\n",
                RemoveSpaceSkipEmpty,
                None,
                IndentStyle::Spaces,
                4
            )
            .unwrap()
            .is_empty()
        );

        // Whitespace-only lines with leading spaces still lose one space.
        let ws = super::plan(
            " a\n   \n b\n",
            RemoveSpaceSkipEmpty,
            None,
            IndentStyle::Spaces,
            4,
        )
        .unwrap();
        assert_eq!(apply(" a\n   \n b\n", &ws), "a\n  \nb\n");

        // Tab-indented lines after an empty line still report the 1-based line number.
        let err = super::plan(
            " a\n\n\tb\n",
            RemoveSpaceSkipEmpty,
            None,
            IndentStyle::Spaces,
            2,
        )
        .unwrap_err();
        assert_eq!(err, IndentError::TabIndent { line: 3 });

        // Mixed indentation still fails.
        let err = super::plan(
            " a\n\n \tb\n",
            RemoveSpaceSkipEmpty,
            None,
            IndentStyle::Spaces,
            2,
        )
        .unwrap_err();
        assert_eq!(err, IndentError::MixedIndent { line: 3 });

        // Only truly empty lines is a no-op.
        assert!(
            super::plan("\n\n", RemoveSpaceSkipEmpty, None, IndentStyle::Spaces, 4)
                .unwrap()
                .is_empty()
        );
    }
}
