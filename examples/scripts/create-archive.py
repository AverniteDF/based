#!/usr/bin/env python3
# --- based-script ---
# name = Create Archive
# description = Create a compressed archive (.tar.gz, .zip, .tar.xz, or .tar) from selected files or folders.
# sandbox = writable-dir
# output_ext = md
#
# [field.paths]
# label = Files and Folders
# type = paths
# required = true
# positional = true
# help = Select one or more files or folders to include in the archive
#
# [field.name]
# label = Archive Name
# type = text
# arg = --name=
# placeholder = Defaults to the first item's name (e.g. based_backup)
#
# [field.format]
# label = Format
# type = choice
# arg = --format
# options = tar.gz | zip | tar.xz | tar
# default = tar.gz
#
# [field.timestamp]
# label = Timestamp Format
# type = text
# arg = --timestamp-format=
# default = _%Y-%m-%d_%H%M
# placeholder = Leave blank for none (strftime or {sec} for seconds since midnight)
#
# [field.exclude]
# label = Exclude Patterns
# type = list
# arg = --exclude
# placeholder = Globs to skip (e.g. *.o, target, /target/ for top-level dir only)
#
# [field.dest]
# label = Destination Folder
# type = dir
# writable = true
# arg = --dest=
# placeholder = Defaults to the allowed writable folder (or first item's parent)
#
# [field.overwrite]
# label = Overwrite existing archive
# type = bool
# arg = --overwrite
# default = false
# --- end-based-script ---
"""
create-archive.py - create a compressed archive (.tar.gz, .zip, .tar.xz, or .tar)
from one or more files and folders.

Designed as a reference Based script that uses `sandbox = writable-dir` and
`BASED_WRITABLE_DIR`. Writes atomically via a temporary file in the destination
folder and prints a Markdown summary to stdout.

Requires only Python 3.8+ (standard library).
"""

import argparse
import fnmatch
import os
import shlex
import stat
import sys
import tarfile
import tempfile
import time
import zipfile

FORMATS = ("tar.gz", "zip", "tar.xz", "tar")
MAX_REPORT_ENTRIES = 200


class ArchiveError(Exception):
    pass


def format_bytes(n: int) -> str:
    if n < 1024:
        return f"{n} B"
    if n < 1024 * 1024:
        return f"{n / 1024:.1f} KB"
    if n < 1024 * 1024 * 1024:
        return f"{n / (1024 * 1024):.2f} MB"
    return f"{n / (1024 * 1024 * 1024):.2f} GB"


def parse_exclude_pattern(raw: str) -> tuple[str, bool, bool] | None:
    """Parse a glob pattern into (pattern, anchored, dir_only).
    - Trailing '/' restricts matches to directories.
    - Leading '/' or './', or any remaining '/', anchors matching to the
      relative path from the input root rather than bare basename.
    """
    p = raw.strip()
    if not p:
        return None
    dir_only = p.endswith("/")
    p = p.rstrip("/")
    anchored = False
    while p.startswith("./"):
        p = p[2:]
        anchored = True
    if p.startswith("/"):
        p = p.lstrip("/")
        anchored = True
    if not p:
        return None
    if "/" in p:
        anchored = True
    return (p, anchored, dir_only)


def is_excluded(
    name: str,
    rel_in_root: str,
    patterns: list[tuple[str, bool, bool]],
    is_dir: bool,
) -> bool:
    for pat, anchored, dir_only in patterns:
        if dir_only and not is_dir:
            continue
        if anchored:
            if fnmatch.fnmatchcase(rel_in_root, pat):
                return True
        elif fnmatch.fnmatchcase(name, pat) or fnmatch.fnmatchcase(rel_in_root, pat):
            return True
    return False


def resolve_destination_dir(dest_arg: str, first_source: str) -> str:
    if dest_arg.strip():
        dest = os.path.abspath(os.path.expanduser(dest_arg.strip()))
    elif os.environ.get("BASED_WRITABLE_DIR"):
        dest = os.path.abspath(os.environ["BASED_WRITABLE_DIR"])
    else:
        dest = os.path.dirname(first_source) or os.getcwd()

    if not os.path.isdir(dest):
        raise ArchiveError(f"Destination folder does not exist: {dest}")

    if os.environ.get("BASED_SANDBOX") == "writable-dir":
        writable = os.environ.get("BASED_WRITABLE_DIR")
        if writable:
            dest_real = os.path.realpath(dest)
            writable_real = os.path.realpath(writable)
            try:
                common = os.path.commonpath([dest_real, writable_real])
            except ValueError:
                common = ""
            if common != writable_real:
                raise ArchiveError(
                    f"Destination folder ({dest}) is outside the allowed writable folder "
                    f"({writable}). Leave Destination Folder blank or pick a folder inside it."
                )

    return dest


def build_archive_name(name_arg: str, first_source: str, fmt: str, timestamp_fmt: str) -> str:
    raw = name_arg.strip()
    if raw:
        if "/" in raw or "\\" in raw or "\0" in raw or raw in (".", ".."):
            raise ArchiveError(f"Archive Name must be a plain file name, not a path: {raw!r}")
        suffix = f".{fmt}"
        if raw.lower().endswith(suffix):
            raw = raw[: -len(suffix)]
        base = raw
    else:
        base = os.path.basename(first_source.rstrip(os.sep)) or "archive"

    if not base:
        base = "archive"

    ts_fmt = timestamp_fmt.strip()
    if ts_fmt:
        now = time.localtime()
        sec_of_day = now.tm_hour * 3600 + now.tm_min * 60 + now.tm_sec
        expanded = ts_fmt.replace("{sec}", f"{sec_of_day:05d}")
        try:
            rendered = time.strftime(expanded, now)
        except ValueError as err:
            raise ArchiveError(f"Invalid Timestamp Format {ts_fmt!r}: {err}") from err
        if "/" in rendered or "\\" in rendered or "\0" in rendered:
            raise ArchiveError(
                f"Timestamp Format must not produce path separators: {rendered!r}"
            )
        base = f"{base}{rendered}"

    return f"{base}.{fmt}"


def collect_entries(
    raw_paths: list[str],
    excludes: list[tuple[str, bool, bool]],
    skip_real_paths: set[str],
) -> tuple[list[tuple[str, str, int]], list[tuple[str, str]]]:
    """Return (entries, skipped) where each entry is (fs_path, arcname, size)."""
    abs_paths: list[str] = []
    for raw in raw_paths:
        if not os.path.lexists(raw):
            raise ArchiveError(f"No such file or directory: {raw}")
        abs_paths.append(os.path.abspath(raw))

    # Determine the base directory for archive-internal paths.
    # - Single folder: archive entries under `<folder_name>/...` (no tarbomb).
    # - Single file: archive entry as `<file_name>`.
    # - Multiple items: relative to their deepest common parent directory.
    if len(abs_paths) == 1:
        single = abs_paths[0]
        base_dir = os.path.dirname(single)
    else:
        try:
            base_dir = os.path.commonpath([os.path.dirname(p) for p in abs_paths])
        except ValueError:
            base_dir = ""

    entries: list[tuple[str, str, int]] = []
    skipped: list[tuple[str, str]] = []
    seen_real: set[str] = set()

    def make_arcname(fs_path: str) -> str:
        if base_dir:
            rel = os.path.relpath(fs_path, base_dir)
        else:
            rel = os.path.basename(fs_path)
        return rel.replace(os.sep, "/")

    def walk_folder(folder_path: str, rel_in_root: str) -> None:
        try:
            names = sorted(os.listdir(folder_path))
        except OSError as err:
            skipped.append((make_arcname(folder_path) + "/", f"could not be listed ({type(err).__name__})"))
            return

        for name in names:
            if name.startswith(".based-archive-") and name.endswith(".tmp"):
                continue
            full = os.path.join(folder_path, name)
            child_rel = f"{rel_in_root}/{name}" if rel_in_root else name
            real = os.path.realpath(full)
            if real in skip_real_paths:
                skipped.append((make_arcname(full), "output archive"))
                continue

            try:
                lst = os.lstat(full)
            except OSError as err:
                skipped.append((make_arcname(full), f"could not be read ({type(err).__name__})"))
                continue

            mode = lst.st_mode
            if stat.S_ISLNK(mode):
                try:
                    st = os.stat(full)
                except OSError:
                    skipped.append((make_arcname(full), "broken symlink"))
                    continue
                if stat.S_ISDIR(st.st_mode):
                    skipped.append((make_arcname(full) + "/", "symlink to directory (not followed)"))
                    continue
                mode = st.st_mode
                size = st.st_size
            else:
                size = lst.st_size

            if stat.S_ISDIR(mode):
                if is_excluded(name, child_rel, excludes, is_dir=True):
                    skipped.append((make_arcname(full) + "/", "excluded"))
                    continue
                walk_folder(full, child_rel)
            elif stat.S_ISREG(mode):
                if is_excluded(name, child_rel, excludes, is_dir=False):
                    skipped.append((make_arcname(full), "excluded"))
                    continue
                if real in seen_real:
                    continue
                seen_real.add(real)
                entries.append((full, make_arcname(full), size))
            else:
                skipped.append((make_arcname(full), "not a regular file"))

    for full in abs_paths:
        real = os.path.realpath(full)
        if real in skip_real_paths:
            skipped.append((make_arcname(full), "output archive"))
            continue
        if os.path.isdir(full):
            walk_folder(full, "")
        elif os.path.isfile(full):
            name = os.path.basename(full)
            if is_excluded(name, name, excludes, is_dir=False):
                skipped.append((make_arcname(full), "excluded"))
                continue
            if real in seen_real:
                continue
            seen_real.add(real)
            entries.append((full, make_arcname(full), os.stat(full).st_size))
        else:
            raise ArchiveError(f"Not a regular file or directory: {full}")

    entries.sort(key=lambda item: item[1])
    return entries, skipped


def write_archive(tmp_path: str, fmt: str, entries: list[tuple[str, str, int]]) -> None:
    if fmt == "zip":
        with zipfile.ZipFile(tmp_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            for fs_path, arcname, _ in entries:
                zf.write(fs_path, arcname=arcname)
    elif fmt == "tar.gz":
        with tarfile.open(tmp_path, "w:gz", compresslevel=6) as tf:
            for fs_path, arcname, _ in entries:
                tf.add(fs_path, arcname=arcname, recursive=False)
    else:
        mode = {"tar.xz": "w:xz", "tar": "w"}[fmt]
        with tarfile.open(tmp_path, mode) as tf:
            for fs_path, arcname, _ in entries:
                tf.add(fs_path, arcname=arcname, recursive=False)


def commit_temp_file(tmp_path: str, dest_path: str, overwrite: bool) -> None:
    if overwrite:
        os.replace(tmp_path, dest_path)
        return
    try:
        os.link(tmp_path, dest_path)
        os.unlink(tmp_path)
    except FileExistsError as err:
        raise ArchiveError(
            f"Archive already exists: {dest_path}\n"
            'Enable "Overwrite existing archive" or choose a different name.'
        ) from err
    except OSError:
        if os.path.lexists(dest_path):
            raise ArchiveError(
                f"Archive already exists: {dest_path}\n"
                'Enable "Overwrite existing archive" or choose a different name.'
            )
        os.replace(tmp_path, dest_path)


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="create-archive.py",
        description="Create a compressed archive from selected files or folders.",
    )
    p.add_argument("paths", nargs="+", metavar="PATH", help="files and/or folders to archive")
    p.add_argument("--name", default="", help="archive base name (without extension)")
    p.add_argument("--format", dest="fmt", choices=FORMATS, default="tar.gz", help="archive format")
    p.add_argument(
        "--timestamp-format",
        default="",
        help="strftime format appended to the archive name (blank for none)",
    )
    p.add_argument("-x", "--exclude", action="append", default=[], help="glob pattern to exclude")
    p.add_argument("--dest", default="", help="destination folder")
    p.add_argument("--overwrite", action="store_true", help="overwrite an existing archive")
    return p


def main(argv: list[str] | None = None) -> int:
    raw_argv = sys.argv[1:] if argv is None else argv
    command_text = shlex.join([sys.argv[0], *raw_argv])
    args = build_parser().parse_args(argv)
    excludes = [p for e in args.exclude if (p := parse_exclude_pattern(e))]

    try:
        first_abs = os.path.abspath(args.paths[0])
        dest_dir = resolve_destination_dir(args.dest, first_abs)
        archive_filename = build_archive_name(
            args.name, first_abs, args.fmt, args.timestamp_format
        )
        dest_path = os.path.join(dest_dir, archive_filename)

        if not args.overwrite and os.path.lexists(dest_path):
            raise ArchiveError(
                f"Archive already exists: {dest_path}\n"
                'Enable "Overwrite existing archive" or choose a different name.'
            )

        skip_real = {os.path.realpath(dest_path)}
        entries, skipped = collect_entries(args.paths, excludes, skip_real)
        if not entries:
            raise ArchiveError("No files to archive (selection was empty or everything was excluded).")

        fd, tmp_path = tempfile.mkstemp(prefix=".based-archive-", suffix=".tmp", dir=dest_dir)
        os.close(fd)
        try:
            write_archive(tmp_path, args.fmt, entries)
            os.chmod(tmp_path, 0o644)
            commit_temp_file(tmp_path, dest_path, args.overwrite)
        except Exception:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass
            raise
    except ArchiveError as err:
        print(f"Error: {err}", file=sys.stderr)
        return 1
    except OSError as err:
        print(f"Error: {err}", file=sys.stderr)
        return 1

    compressed_size = os.path.getsize(dest_path)
    raw_size = sum(size for _, _, size in entries)
    if raw_size > 0:
        ratio = (1.0 - compressed_size / raw_size) * 100.0
        ratio_text = f"{ratio:.1f}% smaller" if ratio >= 0 else f"{-ratio:.1f}% larger"
    else:
        ratio_text = "n/a"

    lines = [
        "# Archive Created",
        "",
        f"- **Command:** `{command_text}`",
        f"- **Archive:** `{dest_path}`",
        f"- **Format:** `{args.fmt}`",
        f"- **Files:** {len(entries):,}",
        f"- **Compressed size:** {format_bytes(compressed_size)} "
        f"(uncompressed: {format_bytes(raw_size)}, {ratio_text})",
    ]
    if skipped:
        lines.append(f"- **Skipped:** {len(skipped):,}")

    lines.extend(["", "## Contents", ""])
    for _, arcname, size in entries[:MAX_REPORT_ENTRIES]:
        lines.append(f"- `{arcname}` ({format_bytes(size)})")
    if len(entries) > MAX_REPORT_ENTRIES:
        lines.append(f"- *… and {len(entries) - MAX_REPORT_ENTRIES:,} more*")

    if skipped:
        lines.extend(["", "## Skipped", ""])
        for path_label, reason in skipped[:MAX_REPORT_ENTRIES]:
            lines.append(f"- `{path_label}` — {reason}")
        if len(skipped) > MAX_REPORT_ENTRIES:
            lines.append(f"- *… and {len(skipped) - MAX_REPORT_ENTRIES:,} more*")

    print("\n".join(lines))
    print(f"Created {dest_path} ({len(entries)} files, {format_bytes(compressed_size)})", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
