#!/usr/bin/env python3
# --- based-script ---
# name = Install Script
# description = Copy a script into your Based scripts folder without running it
# sandbox = writable-dir
#
# [field.source]
# label = Source file
# type = file
# required = true
# arg = --source=
# help = Choose a script with a shebang
#
# [field.name]
# label = File name
# type = text
# arg = --name=
# placeholder = Defaults to the source file name
# --- end-based-script ---

import argparse
import os
from pathlib import Path
import shutil
import stat
import sys
import tempfile
import unicodedata


def scripts_directory():
    data_home = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    if not data_home.is_absolute():
        raise ValueError("XDG_DATA_HOME must be an absolute path.")
    return data_home / "based" / "scripts"


def check_sandbox(directory):
    mode = os.environ.get("BASED_SANDBOX")
    if mode == "read-only":
        raise ValueError(f"Choose Allow Writing to Folder… and select {directory}.")
    if mode == "writable-dir":
        allowed = os.environ.get("BASED_WRITABLE_DIR")
        if not allowed or not directory.resolve().is_relative_to(Path(allowed).resolve()):
            raise ValueError(f"Select {directory} as the allowed writable folder.")


def install_script(source, name, directory):
    if not name or name.startswith(".") or "/" in name or any(
        unicodedata.category(char) == "Cc" for char in name
    ):
        raise ValueError("Enter a visible file name without slashes or control characters.")

    # Open without blocking so a FIFO entered in the file field can be rejected.
    with open(source, "rb", opener=lambda path, flags: os.open(path, flags | os.O_NONBLOCK)) as script:
        if not stat.S_ISREG(os.fstat(script.fileno()).st_mode):
            raise ValueError("Choose a regular script file.")
        first_line = script.readline(256)
        if not first_line.startswith(b"#!") or not first_line[2:].strip():
            raise ValueError("The source script must start with a shebang (#!).")
        script.seek(0)

        directory.mkdir(parents=True, exist_ok=True)
        destination = directory / name
        with tempfile.NamedTemporaryFile(dir=directory, prefix=".install-script-") as staged:
            shutil.copyfileobj(script, staged)
            staged.flush()
            os.fchmod(staged.fileno(), 0o700)
            os.fsync(staged.fileno())
            try:
                # Publish the completed file atomically without replacing an existing entry.
                os.link(staged.name, destination)
            except FileExistsError:
                raise ValueError(f"{destination} already exists. Choose a different file name.") from None
    return destination


def main():
    parser = argparse.ArgumentParser(description="Install a script for Based.")
    parser.add_argument("--source", required=True, type=Path)
    parser.add_argument("--name", help="File name to use in the Based scripts folder")
    args = parser.parse_args()

    try:
        source = args.source.expanduser()
        directory = scripts_directory()
        check_sandbox(directory)
        destination = install_script(source, args.name or source.name, directory)
    except (OSError, ValueError, RuntimeError) as error:
        print(f"Could not install script: {error}", file=sys.stderr)
        return 1

    print(f"Installed script: {destination}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
