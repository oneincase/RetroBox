#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACE="$(cd "$ROOT/.." && pwd)"
cd "$WORKSPACE"
python3 prototype/scripts/check-docs.py
CARGO_INCREMENTAL=0 RUSTFLAGS="-D warnings" cargo check --workspace --all-targets
CARGO_INCREMENTAL=0 cargo test --workspace --quiet
"$ROOT/scripts/build-macos.sh"
test -x target/RetroBox.app/Contents/MacOS/retrobox
test -f target/RetroBox.app/Contents/Resources/RetroBox.icns
test -f target/RetroBox.app/Contents/Resources/fceumm_libretro.dylib
plutil -lint target/RetroBox.app/Contents/Info.plist
"$ROOT/scripts/sweep-target.sh" || true
echo "macOS smoke test passed"
