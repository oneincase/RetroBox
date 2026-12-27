#!/usr/bin/env bash
# A2 ARM64 debug build. Pass --setup to provision missing SDK and Rust tools.
set -euo pipefail
cd "$(dirname "$0")/../.."
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"
ndk=30.0.16248370
gradle_version=9.5.0
tools="$PWD/target/android-tools"
if [[ ${1:-} == --setup ]]; then
    shift
    rustup target add aarch64-linux-android
    if [[ "$(cargo ndk --version 2>/dev/null || true)" != 'cargo-ndk 4.1.2' ]]; then
        cargo install cargo-ndk --version 4.1.2 --locked
    fi
    if [[ ! -f "$ANDROID_HOME/platforms/android-37.0/android.jar" ||
          ! -f "$ANDROID_HOME/ndk/$ndk/source.properties" ||
          ! -x "$ANDROID_HOME/build-tools/36.0.0/zipalign" ||
          ! -x "$ANDROID_HOME/platform-tools/adb" ]]; then
        sdkmanager --sdk_root="$ANDROID_HOME" 'platforms;android-37.0' "ndk;$ndk" 'build-tools;36.0.0' platform-tools
    fi
fi
gradle_bin="$tools/gradle-$gradle_version/bin/gradle"
for candidate in "$(command -v gradle || true)" "${GRADLE_USER_HOME:-$HOME/.gradle}"/wrapper/dists/gradle-9.5.0-bin/*/gradle-9.5.0/bin/gradle; do
    if [[ -x "$candidate" ]] && "$candidate" --version | grep -Fx 'Gradle 9.5.0' >/dev/null; then
        gradle_bin="$candidate"
        break
    fi
done
if [[ ! -x "$gradle_bin" ]]; then
    mkdir -p "$tools"
    zip="$tools/gradle-9.5.0-bin.zip"
    curl -fLsS --retry 2 "https://services.gradle.org/distributions/gradle-9.5.0-bin.zip" -o "$zip"
    echo "553c78f50dafcd54d65b9a444649057857469edf836431389695608536d6b746  $zip" | shasum -a 256 -c -
    unzip -qo "$zip" -d "$tools"
fi
"$gradle_bin" -p platforms/android :app:assembleDebug :app:assembleDebugAndroidTest "$@"
apk=platforms/android/app/build/outputs/apk/debug/app-debug.apk
"$ANDROID_HOME/build-tools/36.0.0/zipalign" -c -P 16 4 "$apk"
bin=$(dirname "$ANDROID_HOME"/ndk/"$ndk"/toolchains/llvm/prebuilt/*/bin/llvm-readelf)
mkdir -p "$tools"
for name in retrobox_android fceumm_libretro; do
    lib="$tools/lib$name.so"
    unzip -p "$apk" "lib/arm64-v8a/lib$name.so" > "$lib"
    "$bin/llvm-readelf" -h "$lib" | grep 'Machine:.*AArch64'
    "$bin/llvm-readelf" -lW "$lib" | awk '$1=="LOAD"{print; n++; if ($NF!="0x4000" && $NF!="0x10000") bad=1} END{exit (!n || bad)}'
    if "$bin/llvm-readelf" -d "$lib" | grep -F 'libc++_shared.so' >/dev/null; then
        echo "Unbundled libc++ dependency in $name" >&2
        exit 1
    fi
    "$bin/llvm-nm" -D --defined-only "$lib" > "$lib.symbols"
done
grep ' T ANativeActivity_onCreate$' "$tools/libretrobox_android.so.symbols"
for symbol in retro_api_version retro_init retro_get_system_info retro_load_game retro_run retro_unload_game retro_deinit; do
    grep -E " T ${symbol}(@@[^ ]+)?$" "$tools/libfceumm_libretro.so.symbols"
done
unzip -tq "$apk" 'assets/licenses/fceumm/Copying' 'assets/licenses/fceumm/source.tgz'
wc -c "$apk"
