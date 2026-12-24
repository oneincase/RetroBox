#!/usr/bin/env bash
set -euo pipefail

# 生成 Linux x86_64 `.tar.gz` 便携压缩包与 `.AppImage`（附 `.sha256` 校验文件）。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
VERSION="${VERSION:-0.2.0}"
APPDIR="$WORKSPACE/target/RetroBox.AppDir"
TAR_OUT="$WORKSPACE/target/RetroBox-${VERSION}-linux-x86_64.tar.gz"
APPIMAGE_OUT="$WORKSPACE/target/RetroBox-${VERSION}-linux-x86_64.AppImage"

"$SCRIPT_DIR/build-linux.sh"

tar -C "$WORKSPACE/target" -czf "$TAR_OUT" "RetroBox.AppDir"
sha256sum "$TAR_OUT" | awk '{print $1}' > "${TAR_OUT}.sha256"
echo "Created $TAR_OUT"

APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
if [[ -n "$APPIMAGETOOL" ]]; then
  ARCH=x86_64 "$APPIMAGETOOL" --no-appstream "$APPDIR" "$APPIMAGE_OUT"
  chmod 755 "$APPIMAGE_OUT"
  sha256sum "$APPIMAGE_OUT" | awk '{print $1}' > "${APPIMAGE_OUT}.sha256"
  echo "Created $APPIMAGE_OUT"
else
  echo "Note: appimagetool not found; skipped .AppImage packaging."
fi
