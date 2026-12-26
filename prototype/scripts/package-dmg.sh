#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
VERSION="${VERSION:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$WORKSPACE/crates/retrobox-app/Cargo.toml" | head -n 1)}"
export RETROBOX_RELEASE_VERSION="${VERSION:?missing app version}"
cd "$WORKSPACE"
VERSION="$VERSION" "$ROOT/scripts/build-macos.sh"
STAGE="$WORKSPACE/target/dmg-staging"
DMG="$WORKSPACE/target/RetroBox-${VERSION}-macos-arm64.dmg"
rm -rf "$STAGE" "$DMG" "${DMG}.sha256"
mkdir -p "$STAGE"
cp -R "$WORKSPACE/target/RetroBox.app" "$STAGE/RetroBox.app"
ln -s /Applications "$STAGE/Applications"
attempt=1
max_attempts=5
while true; do
  if hdiutil create -volname "RetroBox" -srcfolder "$STAGE" -ov -format ULFO "$DMG"; then
    break
  fi
  if [[ "$attempt" -ge "$max_attempts" ]]; then
    echo "ERROR: hdiutil create failed after $max_attempts attempts" >&2
    exit 1
  fi
  echo "WARN: hdiutil create failed (attempt $attempt/$max_attempts), retrying in 4s..." >&2
  rm -f "$DMG"
  sleep 4
  attempt=$((attempt + 1))
done
rm -rf "$STAGE"
if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
  codesign --force --sign "$APPLE_SIGNING_IDENTITY" --timestamp "$DMG"
fi
if [[ -n "${APPLE_NOTARY_KEY_PATH:-}" && -n "${APPLE_NOTARY_KEY_ID:-}" && -n "${APPLE_NOTARY_ISSUER_ID:-}" ]]; then
  xcrun notarytool submit "$DMG" \
    --key "$APPLE_NOTARY_KEY_PATH" \
    --key-id "$APPLE_NOTARY_KEY_ID" \
    --issuer "$APPLE_NOTARY_ISSUER_ID" \
    --wait
  xcrun stapler staple "$DMG"
fi
(cd "$WORKSPACE/target" && shasum -a 256 "$(basename "$DMG")" > "${DMG}.sha256")
echo "Created $DMG"
