#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${DECKCAST_VERSION:-0.1.4}"
ARCH="${DECKCAST_ARCH:-amd64}"
PKG_DIR="$ROOT_DIR/target/deb-stage/deckcast_${VERSION}_${ARCH}"
OUT_DIR="$ROOT_DIR/dist"
DEB_FILE="$OUT_DIR/deckcast_${VERSION}_${ARCH}.deb"

echo "==> Staging Debian package deckcast_${VERSION}_${ARCH}.deb"
rm -rf "$PKG_DIR"
mkdir -p \
  "$PKG_DIR/DEBIAN" \
  "$PKG_DIR/usr/bin" \
  "$PKG_DIR/usr/share/applications" \
  "$PKG_DIR/usr/share/icons/hicolor/scalable/apps" \
  "$PKG_DIR/usr/share/doc/deckcast" \
  "$OUT_DIR"
chmod 0755 "$PKG_DIR" "$PKG_DIR/DEBIAN" "$PKG_DIR/usr" "$PKG_DIR/usr/bin" "$PKG_DIR/usr/share" "$PKG_DIR/usr/share/applications" "$PKG_DIR/usr/share/icons" "$PKG_DIR/usr/share/icons/hicolor" "$PKG_DIR/usr/share/icons/hicolor/scalable" "$PKG_DIR/usr/share/icons/hicolor/scalable/apps" "$PKG_DIR/usr/share/doc" "$PKG_DIR/usr/share/doc/deckcast"

if [[ ! -f "$ROOT_DIR/target/release/deckcast" || ! -f "$ROOT_DIR/target/release/deckcast-cli" ]]; then
  echo "==> Building release binaries..."
  cargo build --release --workspace --manifest-path "$ROOT_DIR/Cargo.toml"
fi

install -m 0755 "$ROOT_DIR/target/release/deckcast" "$PKG_DIR/usr/bin/deckcast"
install -m 0755 "$ROOT_DIR/target/release/deckcast-cli" "$PKG_DIR/usr/bin/deckcast-cli"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.desktop" "$PKG_DIR/usr/share/applications/deckcast.desktop"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.svg" "$PKG_DIR/usr/share/icons/hicolor/scalable/apps/deckcast.svg"

cat > "$PKG_DIR/usr/share/doc/deckcast/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: DeckCast
License: MIT

Files: *
Copyright: 2026 DeckCast Contributors
License: MIT
 Permission is hereby granted, free of charge, to any person obtaining a copy
 of this software and associated documentation files (the "Software"), to deal
 in the Software without restriction, including without limitation the rights
 to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 copies of the Software, subject to the following conditions:
 The above copyright notice and this permission notice shall be included in all
 copies or substantial portions of the Software.
EOF

INSTALLED_SIZE="$(du -sk "$PKG_DIR/usr" | awk '{print $1}')"

cat > "$PKG_DIR/DEBIAN/control" <<EOF
Package: deckcast
Version: ${VERSION}
Section: video
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_SIZE}
Maintainer: DeckCast Maintainers <maintainers@deckcast.dev>
Depends: libc6, ffmpeg, libgl1, libx11-6, libxkbcommon0, pipewire-audio | pulseaudio-utils, gstreamer1.0-tools, gstreamer1.0-pipewire, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good
Recommends: mesa-va-drivers, intel-media-va-driver, vainfo, xdotool
Description: Low-latency multi-platform network external display
 Turn any Linux, Windows, or macOS computer into a low-latency wireless or
 USB-C external display for another computer (designed first for Steam Deck
 OLED running SteamOS and Debian Linux laptops).
 Supports mDNS zero-config discovery, 6-digit PIN & QR pairing, hardware
 VA-API/NVENC acceleration, Mirror and Extended Second Display modes, system
 audio streaming, and optional remote mouse/keyboard forwarding.
EOF

dpkg-deb --build --root-owner-group "$PKG_DIR" "$DEB_FILE"
echo "==> Built Debian package: $DEB_FILE"
ls -lh "$DEB_FILE"
