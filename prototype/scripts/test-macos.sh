#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
cd "$WORKSPACE"
cargo fmt --check
cargo test --workspace --quiet
"$ROOT/scripts/build-macos.sh"
test -x target/RetroBox.app/Contents/MacOS/retrobox-prototype
test -f target/RetroBox.app/Contents/Resources/fceumm_libretro.dylib
plutil -lint target/RetroBox.app/Contents/Info.plist
echo "macOS smoke test passed"
