#!/usr/bin/env bash
# Run on a trusted Apple Silicon checkout only. No inbound Actions runner.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ "$(uname -sm)" == "Darwin arm64" ]]
export RUSTFLAGS="-D warnings" CARGO_INCREMENTAL=0
[[ "$(rustc --version)" == "rustc 1.97.1 "* ]] || export RUSTUP_TOOLCHAIN=1.97.1
[[ "$(rustc --version)" == "rustc 1.97.1 "* ]]
mode=${1:-check}
case "$mode" in
    check|status) [[ $# -le 1 ]] ;;
    stage) [[ $# == 2 ]] ;;
    *) echo 'Usage: ci-macos-local.sh [check|status|stage VERSION]' >&2; exit 2 ;;
esac
export GITHUB_SHA="$(git rev-parse HEAD)"
clean() {
    [[ "$(git rev-parse HEAD)" == "$GITHUB_SHA" && -z "$(git status --porcelain)" ]] ||
        { echo "Expected a clean checkout at $GITHUB_SHA" >&2; exit 1; }
}
if [[ "$mode" != check ]]; then
    clean
    repo=$(gh repo view --json nameWithOwner --jq .nameWithOwner)
    [[ "$repo" == oneincase/RetroBox ]]
    [[ "$(gh api "repos/$repo/commits/main" --jq .sha)" == "$GITHUB_SHA" ]]
fi
if [[ "$mode" == stage ]]; then
    VERSION=$2
    base=$(sed -n 's/^version = "\([^"]*\)"/\1/p' crates/retrobox-app/Cargo.toml | head -1)
    [[ "$VERSION" == "$base" || ( "$VERSION" == "$base"-* && "${VERSION#"$base"-}" =~ ^(beta|rc)\.[1-9][0-9]*$ ) ]]
    export VERSION
    # Build from the named commit, never from ignored development dylibs.
    export RETROBOX_CORE_CACHE="$PWD/target/core-inputs"
    unset CARGO_TARGET_DIR
    work=$(mktemp -d)
    trap 'rm -r "$work"' EXIT
    if ! python3 prototype/scripts/core_inputs.py check-mac-cache; then
        url=$(gh workflow run core-snapshot.yml --repo "$repo" --ref main -f export_locked=true)
        run_id=${url##*/}
        [[ "$run_id" =~ ^[0-9]+$ ]]
        gh run watch "$run_id" --repo "$repo" --exit-status --interval 10
        gh run download "$run_id" --repo "$repo" --name reviewed-core-inputs --dir "$work/archives"
        python3 prototype/scripts/core_inputs.py import-locked "$work/archives"
    fi
    git archive "$GITHUB_SHA" | tar -x -C "$work"
    cd "$work"
fi
report() {
    gh api -X POST "repos/$repo/statuses/$GITHUB_SHA" -f context='macOS ARM64 / local' \
        -f state="$1" -f description="$2" --silent
}
if [[ "$mode" == status ]]; then
    report pending 'Running on local Apple Silicon'
    trap 'report failure "Local macOS validation failed"' EXIT
fi
cargo check --locked --workspace --all-targets
cargo test --locked --workspace --no-fail-fast
if [[ "$mode" == status ]]; then
    clean
    report success 'Rust 1.97.1 all targets and workspace tests passed'
    trap - EXIT
fi
if [[ "$mode" != stage ]]; then exit 0; fi

export BUILD_VITA3K=1 BUILD_CEMU=1 BUILD_CITRA_VULKAN=1 VITA3K_JOBS=4 VITA3K_USE_LTO=0
export STRICT_CORES=1 CLEAN_CORE_BUILD_DIRS=1
RETROBOX_UPDATE_PUBKEY_B64=$(gh variable get RETROBOX_UPDATE_PUBKEY_B64 --repo "$repo")
export RETROBOX_UPDATE_PUBKEY_B64
: "${RETROBOX_UPDATE_PUBKEY_B64:?}"
bash prototype/scripts/build-cores-macos.sh all
REBUILT=true python3 prototype/scripts/core_provenance.py record macos
cargo test --locked -p retrobox-app --test runtime_smoke all_bundled_cores_pass_abi_and_loader_probe -- --ignored --nocapture
bash prototype/scripts/package-dmg.sh
app=target/RetroBox.app
test -x "$app/Contents/Resources/jre/bin/java"
test -f "$app/Contents/Frameworks/libMoltenVK.dylib"
test -f "$app/Contents/Resources/RetroBox.icns"
plutil -lint "$app/Contents/Info.plist"
codesign --verify --strict --deep "$app"
"$app/Contents/MacOS/retrobox" --verify-release-build "$VERSION" "$RETROBOX_UPDATE_PUBKEY_B64"
mkdir dist
name="RetroBox-$VERSION-macos-arm64"
ditto -c -k --sequesterRsrc --keepParent "$app" "dist/$name.app.zip"
cp "target/$name.dmg" dist/
python3 prototype/scripts/core_provenance.py packages macos
gh release create "stage-macos-$VERSION-$GITHUB_SHA" --draft --repo "$repo" --target "$GITHUB_SHA" \
    --title "Internal macOS staging $VERSION $GITHUB_SHA" --notes "Do not publish. Local macOS acceptance for $GITHUB_SHA." \
    "dist/$name.app.zip" "dist/$name.dmg" dist/core-provenance-macos-v1.json
