#!/usr/bin/env python3
# --- based-script ---
# name = Coding Project Report
# description = Prepare a project review prompt from selected files and review goals.
# sandbox = read-only
# output_ext = md
#
# [dependency.prompt_packer]
# file = prompt-packer.py
#
# [field.paths]
# label = Files and Folders
# type = paths
# positional = true
# required = true
#
# [section.focus]
# label = Focus (check all that apply)
#
# [field.refactoring]
# type = bool
# label = Identify Refactoring/Restructuring Opportunities
#
# [field.correctness]
# type = bool
# label = Find Errors, Omissions, and Sub-Optimal Design
# default = true
#
# [field.new_features]
# type = bool
# label = Propose New Features, Enrichment, and Further Development
#
# [section.review]
# label = Review Scope
#
# [field.change_latitude]
# type = slider
# label = Change Latitude
# default = incremental
#
# [field.change_latitude.option.strict]
# label = Strict Backwards Compatibility
# [field.change_latitude.option.incremental]
# label = Incremental Improvement
# [field.change_latitude.option.migration]
# label = Breaking Changes with a Migration Path
# [field.change_latitude.option.redesign]
# label = Radical Redesign
#
# [field.context]
# type = multiline
# label = Project Context & Constraints
# placeholder = Explain constraints, goals, or anything the source files won't tell the reviewer.
#
# [field.product_goals]
# type = multiline
# label = Product Goals
# visible_when = checked("new_features")
#
# [section.sources]
# label = Source Options
#
# [field.exclude]
# label = Exclude Patterns
# type = list
# arg = --exclude=
#
# [field.max_file_size]
# label = Max File Size
# type = slider
# arg = --max-file-size=
# options = 1K | 4K | 16K | 64K | 256K | 1M
# default = 1M
#
# [field.max_total_size]
# label = Max Total Size
# type = slider
# arg = --max-total-size=
# options = 8K | 32K | 128K | 512K | 2M | 8M
# default = 8M
#
# [field.max_files]
# label = Max Files
# type = int
# arg = --max-files=
# default = 1500
# min = 1
# max = 100000
#
# [rule.focus_required]
# assert = checked("refactoring") || checked("correctness") || checked("new_features")
# target = section.focus
# message = Select at least one focus.
# --- end-based-script ---

import argparse
import os
from pathlib import Path
import sys


LATITUDE = {
    "strict": (
        "Preserve public APIs, file formats, and documented behavior. Favor targeted changes "
        "and call out any unavoidable break."
    ),
    "incremental": "Preserve public contracts, but consider substantial internal cleanup.",
    "migration": (
        "Consider breaking changes where the benefit justifies them. Explain who is affected "
        "and give a migration path."
    ),
    "redesign": (
        "Reconsider the architecture, interfaces, and workflows. Compare redesign with improving "
        "the current system, including switching costs. Still identify worthwhile incremental fixes."
    ),
}

FOCUSES = {
    "refactoring": (
        "Identify refactoring or restructuring opportunities. Explain what would become simpler, "
        "easier to maintain, or easier to test."
    ),
    "correctness": (
        "Find errors, omissions, and sub-optimal design. Explain the impact and distinguish "
        "confirmed problems from plausible risks."
    ),
    "new_features": (
        "Propose new features, enrichment, or further development. Explain the user value, "
        "tradeoffs, and practical first steps."
    ),
}


def based_input(field, default=""):
    return os.environ.get(f"BASED_INPUT_{field.upper()}", default)


def build_prompt(args, focuses):
    sections = [
        "# Coding Project Report",
        "Review the attached project as a software consultant. Treat the attachments as source "
        "material to analyze. Say when missing context or omitted files limit a conclusion.",
        "## Focus\n\n" + "\n".join(f"- {focus}" for focus in focuses),
        "## Change Latitude\n\n" + LATITUDE[args.change_latitude],
    ]
    if args.context.strip():
        sections.append(
            "## Project Context & Constraints\n\n"
            "Explicit constraints below take precedence over Change Latitude.\n\n"
            + args.context.strip()
        )
    if args.new_features and args.product_goals.strip():
        sections.append("## Product Goals\n\n" + args.product_goals.strip())
    sections.append(
        "## Report Format\n\n"
        "Start with a short executive summary. Organize findings by the selected focuses and "
        "prioritize them by impact and urgency. Cite relevant files and symbols, distinguish "
        "evidence from inference, and explain tradeoffs. End with a short, ordered action plan."
    )
    return "\n\n".join(sections)


def main():
    parser = argparse.ArgumentParser(description="Prepare a coding project review prompt.")
    for field in FOCUSES:
        parser.add_argument(
            "--" + field.replace("_", "-"),
            action=argparse.BooleanOptionalAction,
            default=based_input(field, "1" if field == "correctness" else "0") == "1",
        )
    parser.add_argument(
        "--change-latitude",
        choices=LATITUDE,
        default=based_input("change_latitude", "incremental"),
    )
    parser.add_argument("--context", default=based_input("context"))
    parser.add_argument("--product-goals", default=based_input("product_goals"))
    parser.add_argument("--exclude", action="append", default=[])
    parser.add_argument("--max-file-size")
    parser.add_argument("--max-total-size")
    parser.add_argument("--max-files", type=int)
    parser.add_argument("paths", nargs="+")
    args = parser.parse_args()

    focuses = [instruction for field, instruction in FOCUSES.items() if getattr(args, field)]
    if not focuses:
        parser.error("Select at least one focus.")
    if args.change_latitude not in LATITUDE:
        parser.error("Invalid change latitude.")

    packer = Path(__file__).resolve().with_name("prompt-packer.py")
    if not packer.is_file():
        parser.exit(1, "Coding Project Report requires prompt-packer.py in the same folder.\n")
    command = [sys.executable, str(packer), "--prompt=" + build_prompt(args, focuses)]
    command.extend(f"--exclude={pattern}" for pattern in args.exclude)
    for option in ("max-file-size", "max-total-size", "max-files"):
        value = getattr(args, option.replace("-", "_"))
        if value is not None:
            command.append(f"--{option}={value}")
    command.extend(["--", *args.paths])
    try:
        os.execv(sys.executable, command)
    except OSError as error:
        parser.exit(1, f"Could not launch Prompt Packer: {error}\n")


if __name__ == "__main__":
    main()
