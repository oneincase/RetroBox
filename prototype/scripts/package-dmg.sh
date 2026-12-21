#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
"$ROOT/scripts/build-macos.sh"
STAGE="$ROOT/target/dmg-staging"
DMG="$ROOT/target/RetroBox-0.1.1-macos-arm64.dmg"
rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$ROOT/target/RetroBox.app" "$STAGE/RetroBox.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "RetroBox" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
rm -rf "$STAGE"
echo "Created $DMG"
