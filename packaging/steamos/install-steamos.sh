#!/usr/bin/env bash
# User-space SteamOS (Steam Deck OLED) installer for DeckCast.
# Runs 100% under /home/deck/ — NEVER modifies rootfs, NEVER runs steamos-readonly disable, NEVER uses pacman.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_DIR="${HOME}/Applications/DeckCast"
DESKTOP_DIR="${HOME}/Desktop"
APPS_DIR="${HOME}/.local/share/applications"
ICONS_DIR="${HOME}/.local/share/icons/hicolor/scalable/apps"

APPIMAGE_SRC="${1:-}"
if [[ -z "$APPIMAGE_SRC" ]]; then
  APPIMAGE_SRC="$(find "$SCRIPT_DIR/../../dist" "$SCRIPT_DIR" -maxdepth 2 -name 'DeckCast-*.AppImage' 2>/dev/null | head -n 1 || true)"
fi

if [[ -z "$APPIMAGE_SRC" || ! -f "$APPIMAGE_SRC" ]]; then
  echo "Usage: $0 /path/to/DeckCast-x.y.z-x86_64.AppImage"
  echo "Could not auto-locate DeckCast-*.AppImage."
  exit 1
fi

echo "==> Installing DeckCast into user-space: $INSTALL_DIR (zero root changes)"
mkdir -p "$INSTALL_DIR" "$APPS_DIR" "$ICONS_DIR" "$DESKTOP_DIR"

cp "$APPIMAGE_SRC" "$INSTALL_DIR/DeckCast.AppImage"
chmod +x "$INSTALL_DIR/DeckCast.AppImage"

if [[ -f "$SCRIPT_DIR/../assets/deckcast.svg" ]]; then
  cp "$SCRIPT_DIR/../assets/deckcast.svg" "$ICONS_DIR/deckcast.svg"
  cp "$SCRIPT_DIR/../assets/deckcast.svg" "$INSTALL_DIR/deckcast.svg"
fi

cat > "$APPS_DIR/deckcast.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=DeckCast
GenericName=Network External Display
Comment=Share Steam Deck screen or use as a low-latency external display
Exec=${INSTALL_DIR}/DeckCast.AppImage
Icon=${INSTALL_DIR}/deckcast.svg
Terminal=false
Categories=Utility;AudioVideo;Network;
StartupNotify=true
EOF

cp "$APPS_DIR/deckcast.desktop" "$DESKTOP_DIR/DeckCast.desktop"
chmod +x "$DESKTOP_DIR/DeckCast.desktop"

echo "==> Installed Desktop & Application Menu shortcuts!"
echo "    Binary:   $INSTALL_DIR/DeckCast.AppImage"
echo "    Shortcut: $DESKTOP_DIR/DeckCast.desktop"

if command -v python3 >/dev/null 2>&1 && [[ -f "$SCRIPT_DIR/add-to-steam.py" ]]; then
  echo "==> Registering DeckCast as a Non-Steam Game for SteamOS Gaming Mode..."
  python3 "$SCRIPT_DIR/add-to-steam.py" "$INSTALL_DIR/DeckCast.AppImage" "$INSTALL_DIR/deckcast.svg" || true
fi

echo ""
echo "==> Running automatic hardware & media environment check:"
"$INSTALL_DIR/DeckCast.AppImage" --cli --diagnostics || true
echo ""
echo "Done! Restart Steam (or switch back to Gaming Mode) to launch DeckCast directly from Library -> Non-Steam."
