#!/usr/bin/env bash
# Build only the pinned upstream Libretro ARM64 core. No ROM or BIOS is fetched.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
rev=e13f3b02101e8e2a73633dd4f86c5a2ee2def8df
sha=1db43e7982549d60460e821f48532d140cdf3268658ee68aadea96cd1e27a17a
out=${1:?output directory}
work="$root/target/android-tools/fceumm-$rev"
assets="${2:?assets directory}/licenses/fceumm"
mkdir -p "$work" "$out/arm64-v8a" "$assets"
out=$(cd "$out" && pwd)
assets=$(cd "$assets" && pwd)
cd "$work"
if [[ ! -f source.tar.gz ]]; then
    curl -fsSL --retry 3 "https://codeload.github.com/libretro/libretro-fceumm/tar.gz/$rev" -o source.part
    echo "$sha  source.part" | shasum -a 256 -c -
    mv source.part source.tar.gz
fi
echo "$sha  source.tar.gz" | shasum -a 256 -c -
# Never reuse previously unpacked sources or object files. NDK make otherwise
# picks up untracked files through the upstream wildcard list.
build=$(mktemp -d "$work/build.XXXXXX")
trap 'python3 -c "import shutil, sys; shutil.rmtree(sys.argv[1])" "$build"' EXIT
cd "$build"
tar -xzf "$work/source.tar.gz" --strip-components 1
"$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk -j4 --no-print-directory APP_ABI=arm64-v8a APP_PLATFORM=android-26 GIT_VERSION=" ${rev:0:10}" V=0
if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 && -f obj/local/arm64-v8a/libretro.so ]]; then
    # Preserve unstripped symbols for AGP extractReleaseNativeDebugMetadata + stripReleaseDebugSymbols.
    cp obj/local/arm64-v8a/libretro.so "$out/arm64-v8a/libfceumm_libretro.so"
else
    cp libs/arm64-v8a/libretro.so "$out/arm64-v8a/libfceumm_libretro.so"
fi
cp Copying Authors "$root/prototype/scripts/build-fceumm-android.sh" "$assets/"
cp "$work/source.tar.gz" "$assets/source.tgz"
