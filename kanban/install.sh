#!/usr/bin/env bash
# Build Onix Kanban and install it for the current user.
set -euo pipefail

cd "$(dirname "$0")"

APP_ID="dev.onix.Kanban"
BIN_NAME="onix-kanban"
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

# Left by earlier versions of this script, from before the app was renamed from `onix`.
OLD_APP_ID="dev.onix.Onix"
rm -f "$BIN_DIR/onix" "$APP_DIR/$OLD_APP_ID.desktop" "$ICON_DIR/$OLD_APP_ID.svg" "$APP_DIR/Onix.desktop"
# Also left by earlier versions, which ignored XDG_DATA_HOME.
OLD_DATA_DIR="$HOME/.local/share"
if [ ! "$DATA_DIR" -ef "$OLD_DATA_DIR" ]; then
    rm -f "$OLD_DATA_DIR/applications/$OLD_APP_ID.desktop" "$OLD_DATA_DIR/icons/hicolor/scalable/apps/$OLD_APP_ID.svg"
fi

# Refresh the launcher menus and icons, for whichever desktop is in use. Not
# update-desktop-database: it only indexes MIME types, and Onix Kanban doesn't open files.
if [ -f "$DATA_DIR/icons/hicolor/index.theme" ]; then
    command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -q "$DATA_DIR/icons/hicolor" || true
fi
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 >/dev/null 2>&1 || true
touch "$DATA_DIR/icons/hicolor"

echo "Installed $BIN_NAME to $BIN_DIR/$BIN_NAME"
echo "Installed launcher to $APP_DIR/$APP_ID.desktop"
