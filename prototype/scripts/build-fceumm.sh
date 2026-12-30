#!/usr/bin/env bash
# One verified source tree per build. Never compile in a reused checkout.
set -euo pipefail
script_dir=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$script_dir/../.." && pwd)
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$root/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/build-fceumm.sh" ]]; then
    if [[ "${4:-}" != "--verify" || "${2:-}" == "$_core_repo"* || -n "${RETROBOX_CORE_DIR:-}" ]]; then
      exec bash "$_core_repo/scripts/build-fceumm.sh" "$@"
    fi
  fi
fi
rev=e13f3b02101e8e2a73633dd4f86c5a2ee2def8df
sha=1db43e7982549d60460e821f48532d140cdf3268658ee68aadea96cd1e27a17a
target=${1:?macos, linux, windows or android}
out=${2:?core output directory}
licenses=${3:?licenses directory}/fceumm
case "$target" in
    macos) platform=osx; ext=dylib ;;
    linux) platform=unix; ext=so ;;
    windows) platform=win; ext=dll ;;
    android) out="$out/arm64-v8a"; ext=so ;;
    *) echo "Unsupported FCEUmm target" >&2; exit 2 ;;
esac
digest() {
    if command -v sha256sum >/dev/null; then
        sha256sum < "$1" | cut -d ' ' -f1
    else
        shasum -a 256 < "$1" | cut -d ' ' -f1
    fi
}
check_digest() {
    if [[ "$(digest "$1")" != "$2" ]]; then
        echo "FCEUmm checksum mismatch: $1" >&2
        exit 1
    fi
}
if [[ ${4:-} == --verify ]]; then
    cmp "$script_dir/build-fceumm.sh" "$licenses/build-fceumm.sh"
    cmp "$script_dir/fceumm-state-probe.c" "$licenses/fceumm-state-probe.c"
    check_digest "$licenses/source.tgz" "$sha"
    check_digest "$out/fceumm_libretro.$ext" "$(cat "$licenses/core.sha256")"
    exit 0
fi
cache="$root/target/android-tools/fceumm-$rev"
mkdir -p "$cache" "$out" "$licenses"
out=$(cd "$out" && pwd)
licenses=$(cd "$licenses" && pwd)
build=$(mktemp -d "$cache/build.XXXXXX")
trap 'rm -r "$build"' EXIT
cd "$build"
if [[ ! -f ../source.tar.gz ]]; then
    curl -fsSL --retry 3 "https://codeload.github.com/libretro/libretro-fceumm/tar.gz/$rev" -o source.part
else
    cp ../source.tar.gz source.part
fi
check_digest source.part "$sha"
tar -xzf source.part --strip-components 1
cp source.part ../source.tar.gz.tmp.$$
mv ../source.tar.gz.tmp.$$ ../source.tar.gz
args=("GIT_VERSION= ${rev:0:10}" HAVE_NTSC=1 HAVE_HDPACK=0 WANT_32BPP=1 DEBUG=0)
# Normalize plain char and floating-point contraction across ARM64 and x86_64.
flags="-fsigned-char -fno-fast-math -ffp-contract=off"
unset CFLAGS CPPFLAGS CXXFLAGS LDFLAGS
if [[ "$target" == android ]]; then
    "$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk \
        APP_ABI=arm64-v8a APP_PLATFORM=android-26 APP_OPTIM=release APP_CFLAGS="$flags" \
        -j4 --no-print-directory "${args[@]}" V=0
    core=libs/arm64-v8a/libretro.so
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        core=obj/local/arm64-v8a/libretro.so
    fi
    name=libfceumm_libretro.so
    cp "$script_dir/build-fceumm-android.sh" "$licenses/"
else
    compiler=${CC:-cc}
    if [[ "$target" == windows ]]; then compiler=${CC:-gcc}; fi
    make -j"${JOBS:-4}" -f Makefile.libretro "platform=$platform" \
        "CC=$compiler -std=gnu17 $flags" "${args[@]}"
    name=fceumm_libretro.$ext
    core=$name
    if [[ "$target" == macos ]]; then
        strip -x "$core"
        codesign -f -s - "$core"
    elif [[ "$target" == linux ]]; then
        strip --strip-unneeded "$core"
    fi
    "$compiler" -std=gnu17 -Isrc/drivers/libretro/libretro-common/include \
        "$script_dir/fceumm-state-probe.c" "./$core" -o probe
    DYLD_LIBRARY_PATH="$build" LD_LIBRARY_PATH="$build" ./probe
    check_digest initial.bin 60264826991a1bc67fa37462d4f972cdce41f7d250e2b7b5a07499fe2e53620f
    check_digest checkpoints.bin 87d5e754e7ee3233f8568c03c9cd32e608ea8f8a435fbf5fb6295bdf4228f98a
    check_digest av.bin 07132bb4dc4585462a893075bb33b95a52852d53c7932745ba5022d4f5652c23
    cp "$script_dir/fceumm-state-probe.c" "$licenses/"
    digest "$core" > "$licenses/core.sha256"
fi
cp source.part "$licenses/source.tgz"
cp Copying Authors "$script_dir/build-fceumm.sh" "$licenses/"
printf '%s\n' "$rev" "$sha" "${args[@]}" "$flags" > "$licenses/build.txt"
cp "$core" "$out/$name.new.$$"
mv "$out/$name.new.$$" "$out/$name"
