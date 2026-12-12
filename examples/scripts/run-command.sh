#!/bin/sh
# --- based-script ---
# name = Run Command
# description = Run a shell command; its standard error opens read-only when present
# sandbox = none
# output = none-unless-stderr
#
# [field.command]
# label = Command
# type = multiline
# required = true
# placeholder = e.g. git commit -am "wip"
#
# [field.emit_stderr]
# label = Emit warnings on stderr
# type = bool
# default = true
# --- end-based-script ---

# Save commands worth reusing as named presets (Presets menu); the preset
# also remembers the sandbox mode and writable folder chosen for it.
# The command runs non-interactively in the active document's folder.
# With Emit warnings on stderr checked (the default), the command's stderr
# reaches Based and opens read-only when it has content; unchecking the
# box discards it instead.
if [ "${BASED_INPUT_EMIT_STDERR:-1}" = "1" ]; then
    exec sh -c "$BASED_INPUT_COMMAND"
fi
exec sh -c "$BASED_INPUT_COMMAND" 2>/dev/null
