#!/usr/bin/env bash
# Compare release outputs on the connected ARM64 Android device and the
# native macOS/Linux build host. ANDROID_SERIAL selects the adb target.
set -euo pipefail
scripts=$(cd "$(dirname "$0")" && pwd)
_root=$(cd "$scripts/../.." && pwd)
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$_root/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/test-fceumm-android.sh" ]]; then
    exec bash "$_core_repo/scripts/test-fceumm-android.sh" "$@"
  fi
fi
case "$(uname -s)" in
    Darwin) host=macos; ext=dylib ;;
    Linux) host=linux; ext=so ;;
    *) echo "Run on macOS or Linux" >&2; exit 2 ;;
esac
: "${ANDROID_NDK_HOME:?Set the NDK path}"
ndk=("$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin/aarch64-linux-android26-clang)
[[ -x "${ndk[0]}" ]] || exit 2
adb get-state | grep -qx device
work=$(mktemp -d)
work=$(cd "$work" && pwd)
remote=
cleanup() {
    if [[ "$remote" =~ ^/data/local/tmp/rb-fceu\.[a-zA-Z0-9]+$ ]]; then
        adb shell "rm -r '$remote'" || echo "Remove temporary probe: $remote" >&2
    fi
    rm -r "$work"
}
trap cleanup EXIT
bash "$scripts/build-fceumm.sh" "$host" "$work" "$work/licenses"
bash "$scripts/build-cores-android.sh" "$work/jni" "$work/assets" fceumm
cd "$work"
cmp licenses/fceumm/build.txt assets/licenses/fceumm/build.txt
tar -xzf licenses/fceumm/source.tgz --strip-components 1
inc=src/drivers/libretro/libretro-common/include
cc -I"$inc" "$scripts/fceumm-state-probe.c" "./fceumm_libretro.$ext" -o native
LD_LIBRARY_PATH="$work" DYLD_LIBRARY_PATH="$work" ./native
cp jni/arm64-v8a/libfceumm_libretro.so libretro.so
"${ndk[0]}" -I"$inc" "$scripts/fceumm-state-probe.c" ./libretro.so -o mobile
remote=$(adb shell mktemp -d /data/local/tmp/rb-fceu.XXXXXXXX | tr -d '\r')
[[ "$remote" =~ ^/data/local/tmp/rb-fceu\.[a-zA-Z0-9]+$ ]]
adb push mobile libretro.so "$remote/"
adb shell "cd '$remote' && LD_LIBRARY_PATH=. ./mobile"
for file in initial.bin checkpoints.bin av.bin; do
    adb pull "$remote/$file" "phone-$file"
    cmp "$file" "phone-$file"
done
echo "FCEUmm initial state, checkpoints, SRAM and A/V match."
