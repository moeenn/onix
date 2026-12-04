#!/usr/bin/env bash
# Build Onix Notes and install it for the current user.
set -euo pipefail

cd "$(dirname "$0")"

APP_ID="dev.onix.Notes"
BIN_NAME="onix-notes"
BIN_DIR="$HOME/.local/bin"
# The desktop only looks in XDG_DATA_HOME for per-user launchers and icons.
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}"
APP_DIR="$DATA_DIR/applications"
ICON_DIR="$DATA_DIR/icons/hicolor/scalable/apps"

cargo build --release

install -Dm755 "target/release/$BIN_NAME" "$BIN_DIR/$BIN_NAME"
install -Dm644 "data/$APP_ID.svg" "$ICON_DIR/$APP_ID.svg"

# The desktop file is named after the app ID so the desktop can match it, and its icon, to
# the app's windows. It's executable because KDE Plasma won't launch it otherwise. Exec is an
# absolute path so the launcher works even if ~/.local/bin isn't on PATH.
mkdir -p "$APP_DIR"
sed "s|^Exec=.*|Exec=$BIN_DIR/$BIN_NAME|" "data/$APP_ID.desktop" > "$APP_DIR/$APP_ID.desktop"
chmod 755 "$APP_DIR/$APP_ID.desktop"

# Refresh the launcher menus and icons, for whichever desktop is in use. Not
# update-desktop-database: it only indexes MIME types, and Onix Notes doesn't open files.
if [ -f "$DATA_DIR/icons/hicolor/index.theme" ]; then
    command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$DATA_DIR/icons/hicolor" || true
fi
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
touch "$DATA_DIR/icons/hicolor"

echo "Installed $BIN_NAME to $BIN_DIR/$BIN_NAME"
echo "Installed launcher to $APP_DIR/$APP_ID.desktop"
