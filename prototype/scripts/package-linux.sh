#!/usr/bin/env bash
set -euo pipefail

# 生成 Linux x86_64 `.tar.gz` 便携压缩包与 `.AppImage`（附 `.sha256` 校验文件）。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$WORKSPACE/target}"
VERSION="${VERSION:-0.3.0}"
APPDIR="$TARGET_DIR/RetroBox.AppDir"
TAR_OUT="$TARGET_DIR/RetroBox-${VERSION}-linux-x86_64.tar.gz"
APPIMAGE_OUT="$TARGET_DIR/RetroBox-${VERSION}-linux-x86_64.AppImage"

"$SCRIPT_DIR/build-linux.sh"

tar -C "$TARGET_DIR" -czf "$TAR_OUT" "RetroBox.AppDir"
(cd "$TARGET_DIR" && sha256sum "$(basename "$TAR_OUT")" > "${TAR_OUT}.sha256")
echo "Created $TAR_OUT"

APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [[ -n "$APPIMAGETOOL" ]]; then
  ARCH=x86_64 "$APPIMAGETOOL" --no-appstream "$APPDIR" "$APPIMAGE_OUT"
  chmod 755 "$APPIMAGE_OUT"
  (cd "$TARGET_DIR" && sha256sum "$(basename "$APPIMAGE_OUT")" > "${APPIMAGE_OUT}.sha256")
  echo "Created $APPIMAGE_OUT"
else
  echo "Note: appimagetool not found; skipped .AppImage packaging."
fi
