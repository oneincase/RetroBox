#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
if [[ ! -x "$ROOT/target/RetroBox.app/Contents/MacOS/retrobox-prototype" ]]; then
  "$ROOT/scripts/build-macos.sh"
fi
exec "$ROOT/target/RetroBox.app/Contents/MacOS/retrobox-prototype" "$@"
