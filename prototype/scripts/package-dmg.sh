#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
cd "$WORKSPACE"
VERSION="${VERSION:-0.2.0}"
VERSION="$VERSION" "$ROOT/scripts/build-macos.sh"
STAGE="$WORKSPACE/target/dmg-staging"
DMG="$WORKSPACE/target/RetroBox-${VERSION}-macos-arm64.dmg"
rm -rf "$STAGE" "$DMG" "${DMG}.sha256"
mkdir -p "$STAGE"
cp -R "$WORKSPACE/target/RetroBox.app" "$STAGE/RetroBox.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "RetroBox" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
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
