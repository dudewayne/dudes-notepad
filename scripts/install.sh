#!/bin/sh
# Builds dnp and installs it for the current user:
#   ~/.local/bin/dnp
#   ~/.local/share/applications/dnp.desktop
#   ~/.local/share/icons/hicolor/{scalable,256x256}/apps/dnp.{svg,png}
#   ~/.local/share/man/man1/dnp.1
# Run with --uninstall to remove those files again.
set -eu

cd "$(dirname "$0")/.."
BIN="${XDG_BIN_HOME:-$HOME/.local/bin}"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
APPS="$DATA/applications"
ICONS="$DATA/icons/hicolor"
MAN="$DATA/man/man1"

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$BIN/dnp" "$APPS/dnp.desktop" \
        "$ICONS/scalable/apps/dnp.svg" "$ICONS/256x256/apps/dnp.png" \
        "$MAN/dnp.1"
else
    cargo build --release
    install -Dm755 target/release/dnp "$BIN/dnp"
    install -Dm644 assets/dnp.desktop "$APPS/dnp.desktop"
    install -Dm644 assets/dnp.svg "$ICONS/scalable/apps/dnp.svg"
    install -Dm644 assets/dnp.png "$ICONS/256x256/apps/dnp.png"
    install -Dm644 assets/dnp.1 "$MAN/dnp.1"
fi

# Let menus and docks notice the change; fine if these tools are missing.
update-desktop-database "$APPS" 2>/dev/null || true
gtk-update-icon-cache -q "$DATA/icons/hicolor" 2>/dev/null || true
echo "done${1:+ ($1)}"
