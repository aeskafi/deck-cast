#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="${DECKCAST_VERSION:-0.1.3}"
APPDIR="$ROOT_DIR/target/DeckCast.AppDir"
OUT_DIR="$ROOT_DIR/dist"
APPIMAGE_OUT="$OUT_DIR/DeckCast-${VERSION}-x86_64.AppImage"
PORTABLE_TAR="$OUT_DIR/DeckCast-${VERSION}-linux-x86_64-portable.tar.gz"

echo "==> Staging SteamOS & Linux portable AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/scalable/apps" "$OUT_DIR"

if [[ ! -f "$ROOT_DIR/target/release/deckcast" || ! -f "$ROOT_DIR/target/release/deckcast-cli" ]]; then
  echo "==> Building release binaries..."
  cargo build --release --workspace --manifest-path "$ROOT_DIR/Cargo.toml"
fi

install -m 0755 "$ROOT_DIR/target/release/deckcast" "$APPDIR/usr/bin/deckcast"
install -m 0755 "$ROOT_DIR/target/release/deckcast-cli" "$APPDIR/usr/bin/deckcast-cli"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.desktop" "$APPDIR/deckcast.desktop"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.desktop" "$APPDIR/usr/share/applications/deckcast.desktop"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.svg" "$APPDIR/deckcast.svg"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.svg" "$APPDIR/.DirIcon"
install -m 0644 "$ROOT_DIR/packaging/assets/deckcast.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/deckcast.svg"

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
export DECKCAST_PORTABLE=1

if [[ "${1:-}" == "--cli" ]]; then
  shift
  exec "$HERE/usr/bin/deckcast-cli" "$@"
fi
exec "$HERE/usr/bin/deckcast" "$@"
EOF
chmod +x "$APPDIR/AppRun"

# Always emit a portable tarball (zero FUSE requirement on SteamOS if FUSE is unavailable)
tar -czf "$PORTABLE_TAR" -C "$ROOT_DIR/target" "DeckCast.AppDir"
echo "==> Built portable SteamOS/Linux tarball: $PORTABLE_TAR"

if command -v appimagetool >/dev/null 2>&1; then
  echo "==> Packaging official Type-2 SquashFS AppImage with appimagetool..."
  ARCH=x86_64 appimagetool --no-appstream "$APPDIR" "$APPIMAGE_OUT"
  chmod +x "$APPIMAGE_OUT"
  echo "==> Built official AppImage: $APPIMAGE_OUT"
else
  echo "==> appimagetool not found in PATH; creating self-extracting portable AppImage runner..."
  cat > "$APPIMAGE_OUT" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
SELF="$(readlink -f "$0")"
CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/deckcast-appimage"
MARKER="$(cksum "$SELF" | awk '{print $1"-"$2}')"
EXTRACT_DIR="$CACHE_DIR/$MARKER"
if [[ ! -x "$EXTRACT_DIR/DeckCast.AppDir/AppRun" ]]; then
  mkdir -p "$EXTRACT_DIR"
  ARCHIVE_LINE="$(awk '/^__DECKCAST_ARCHIVE_BELOW__$/ {print NR + 1; exit 0;}' "$SELF")"
  tail -n "+${ARCHIVE_LINE}" "$SELF" | tar -xz -C "$EXTRACT_DIR"
fi
exec "$EXTRACT_DIR/DeckCast.AppDir/AppRun" "$@"
__DECKCAST_ARCHIVE_BELOW__
STUB
  cat "$PORTABLE_TAR" >> "$APPIMAGE_OUT"
  chmod +x "$APPIMAGE_OUT"
  echo "==> Built portable self-running AppImage: $APPIMAGE_OUT"
fi

ls -lh "$APPIMAGE_OUT" "$PORTABLE_TAR"
