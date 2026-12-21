#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
cargo build --release
APP="$ROOT/target/RetroBox.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/retrobox-prototype "$APP/Contents/MacOS/retrobox-prototype"
cp macos/Info.plist "$APP/Contents/Info.plist"
cp macos/RetroBox.entitlements "$APP/Contents/Resources/RetroBox.entitlements"
CORE_SOURCE="${RETROBOX_NES_CORE_SOURCE:-$ROOT/macos/fceumm_libretro.dylib}"
if [[ -f "$CORE_SOURCE" ]]; then
  cp "$CORE_SOURCE" "$APP/Contents/Resources/fceumm_libretro.dylib"
  chmod +x "$APP/Contents/Resources/fceumm_libretro.dylib"
else
  echo "Warning: no bundled NES core at $CORE_SOURCE. Set RETROBOX_NES_CORE_SOURCE to include one." >&2
fi
NDS_CORE_SOURCE="${RETROBOX_NDS_CORE_SOURCE:-$ROOT/macos/melonds_libretro.dylib}"
if [[ -f "$NDS_CORE_SOURCE" ]]; then
  cp "$NDS_CORE_SOURCE" "$APP/Contents/Resources/melonds_libretro.dylib"
  chmod +x "$APP/Contents/Resources/melonds_libretro.dylib"
else
  echo "Warning: no bundled NDS core at $NDS_CORE_SOURCE. Set RETROBOX_NDS_CORE_SOURCE to include one." >&2
fi
if [[ -d "$ROOT/macos/freebios" ]]; then
  mkdir -p "$APP/Contents/Resources/bios"
  cp "$ROOT/macos/freebios/bios7.bin" "$APP/Contents/Resources/bios/bios7.bin"
  cp "$ROOT/macos/freebios/bios9.bin" "$APP/Contents/Resources/bios/bios9.bin"
  cp "$ROOT/macos/freebios/README.txt" "$APP/Contents/Resources/bios/README.txt"
fi
chmod +x "$APP/Contents/MacOS/retrobox-prototype"
echo "Built $APP"
