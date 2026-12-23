#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
ROM="${1:-}"
if [[ -z "$ROM" || ! -f "$ROM" ]]; then
  echo "Usage: $0 /path/to/legal-game.nes" >&2
  exit 2
fi
CORE="$WORKSPACE/target/RetroBox.app/Contents/Resources/fceumm_libretro.dylib"
if [[ ! -f "$CORE" ]]; then "$ROOT/scripts/build-macos.sh"; fi
cd "$WORKSPACE"
RETROBOX_NES_CORE="$CORE" RETROBOX_NES_ROM="$ROM" \
  cargo test -p retrobox-prototype --test nes_runtime -- --ignored --nocapture
echo "Real NES core verification passed for $ROM"
