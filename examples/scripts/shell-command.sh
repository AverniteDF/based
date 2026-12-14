#!/bin/sh
# --- based-script ---
# name = Shell Command
# description = Run a shell command with live streaming, buffered document, or silent background output
# sandbox = none
# output = stream
# output_field = output
#
# [field.command]
# label = Command
# type = multiline
# monospace = true
# required = true
# placeholder = e.g. git status
#
# [field.working_dir]
# label = Working Directory
# type = dir
# placeholder = Active folder (default)
#
# [field.output]
# label = Output
# type = choice
# default = stream
#
# [field.output.option.stream]
# label = Stream
# [field.output.option.buffered]
# label = Buffered
# [field.output.option.none]
# label = None
# --- end-based-script ---

# Save commands worth reusing as named presets (Presets menu); each preset
# remembers its command, working directory, output mode, and sandbox settings.
if [ -n "${BASED_INPUT_WORKING_DIR:-}" ]; then
    cd "$BASED_INPUT_WORKING_DIR" || exit 1
fi
exec sh -c "$BASED_INPUT_COMMAND"
