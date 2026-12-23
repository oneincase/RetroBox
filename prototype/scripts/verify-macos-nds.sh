#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
ROM="${1:?usage: verify-macos-nds.sh /path/to/legal-game.nds}"
CORE="${RETROBOX_NDS_CORE:-$WORKSPACE/platforms/macos/melonds_libretro.dylib}"
[[ -f "$CORE" ]] || { echo "NDS core not found: $CORE" >&2; exit 2; }
[[ -f "$ROM" ]] || { echo "NDS ROM not found: $ROM" >&2; exit 2; }
cd "$WORKSPACE"
RETROBOX_NDS_CORE="$CORE" RETROBOX_NDS_ROM="$ROM" cargo test -p retrobox-app --test nds_runtime -- --ignored --nocapture
