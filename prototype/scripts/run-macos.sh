#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="$ROOT/../target/RetroBox.app/Contents/MacOS/retrobox-prototype"
if [[ ! -x "$BIN" ]]; then
  "$ROOT/scripts/build-macos.sh"
fi
exec "$BIN" "$@"
