#!/usr/bin/env bash
set -euo pipefail

if [[ -n "${CARGO_INSTALL_ROOT:-}" ]]; then
  CARGO_BIN="$CARGO_INSTALL_ROOT/bin/based"
else
  CARGO_BIN="${CARGO_HOME:-$HOME/.cargo}/bin/based"
fi
APPLICATIONS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICONS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor"
ICON_NAME="io.github.AverniteDF.Based"

removed=0
remove_file() {
  if [[ -f "$1" ]]; then
    rm -- "$1"
    removed=1
  fi
}

remove_file "$APPLICATIONS_DIR/io.github.AverniteDF.Based.desktop"
remove_file "$ICONS_DIR/scalable/apps/$ICON_NAME.svg"
remove_file "$ICONS_DIR/128x128/apps/$ICON_NAME.png"
remove_file "$CARGO_BIN"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -f -t "$ICONS_DIR" || true
fi
if command -v update-desktop-database >/dev/null 2>&1 &&
  [[ -d "$APPLICATIONS_DIR" ]]; then
  update-desktop-database "$APPLICATIONS_DIR" || true
fi

if [[ "$removed" -eq 0 ]]; then
  echo "Based did not appear to be installed in this location."
else
  echo "Removed Based. Snapshots and settings under \$XDG_DATA_HOME/based were left alone."
fi
