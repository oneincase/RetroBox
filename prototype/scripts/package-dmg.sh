#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
cd "$WORKSPACE"
"$ROOT/scripts/build-macos.sh"
STAGE="$WORKSPACE/target/dmg-staging"
DMG="$WORKSPACE/target/RetroBox-0.1.1-macos-arm64.dmg"
rm -rf "$STAGE" "$DMG"
mkdir -p "$STAGE"
cp -R "$WORKSPACE/target/RetroBox.app" "$STAGE/RetroBox.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "RetroBox" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
rm -rf "$STAGE"
echo "Created $DMG"
