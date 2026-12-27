#!/usr/bin/env bash
# Android ARM64 build & verification. Pass --setup to provision tools and --release for signed APK + AAB.
set -euo pipefail
cd "$(dirname "$0")/../.."
export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"
ndk=30.0.16248370
gradle_version=9.5.0
tools="$PWD/target/android-tools"

setup_tools=0
release_mode=0
gradle_args=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --setup)
            setup_tools=1
            shift
            ;;
        --release)
            release_mode=1
            shift
            ;;
        *)
            gradle_args+=("$1")
            shift
            ;;
    esac
done

if [[ $setup_tools == 1 ]]; then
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

bin=$(dirname "$ANDROID_HOME"/ndk/"$ndk"/toolchains/llvm/prebuilt/*/bin/llvm-readelf)
bt="$ANDROID_HOME/build-tools/36.0.0"

verify_archive() {
    local archive=$1
    local prefix=$2
    local is_release=$3
    local tmp_dir
    tmp_dir=$(mktemp -d "$tools/verify.XXXXXX")
    trap 'rm -rf "$tmp_dir"' RETURN

    for name in retrobox_android fceumm_libretro; do
        local lib="$tmp_dir/lib$name.so"
        unzip -p "$archive" "${prefix}lib/arm64-v8a/lib$name.so" > "$lib"
        "$bin/llvm-readelf" -h "$lib" | grep 'Machine:.*AArch64'
        "$bin/llvm-readelf" -lW "$lib" | awk '$1=="LOAD"{print; n++; if ($NF!="0x4000" && $NF!="0x10000") bad=1} END{exit (!n || bad)}'
        if "$bin/llvm-readelf" -d "$lib" | grep -F 'libc++_shared.so' >/dev/null; then
            echo "Unbundled libc++ dependency in $name ($archive)" >&2
            exit 1
        fi
        "$bin/llvm-nm" -D --defined-only "$lib" > "$lib.symbols"
        cp "$lib" "$lib.symbols" "$tools/"
    done

    grep ' T ANativeActivity_onCreate$' "$tools/libretrobox_android.so.symbols"
    for symbol in retro_api_version retro_init retro_get_system_info retro_load_game retro_run retro_unload_game retro_deinit; do
        grep -E " T ${symbol}(@@[^ ]+)?$" "$tools/libfceumm_libretro.so.symbols"
    done
    if [[ $is_release == 1 ]]; then
        if grep -E 'Java_com_retrobox_(Cloud|CredentialBridge|GameInput)InstrumentedTest_' "$tools/libretrobox_android.so.symbols"; then
            echo "Debug instrumentation symbols leaked into release binary ($archive)" >&2
            exit 1
        fi
    fi

    unzip -tq "$archive" \
        "${prefix}assets/licenses/fceumm/Copying" \
        "${prefix}assets/licenses/fceumm/Authors" \
        "${prefix}assets/licenses/fceumm/build-fceumm-android.sh" \
        "${prefix}assets/licenses/fceumm/source.tgz" \
        "${prefix}assets/licenses/RetroBox-LICENSE" \
        "${prefix}assets/licenses/THIRD_PARTY.md" \
        "${prefix}assets/licenses/PRIVACY.md" \
        "${prefix}assets/licenses/NES_CORE.md" \
        "${prefix}assets/licenses/build-android.sh"
}

mkdir -p "$tools"

if [[ $release_mode == 1 ]]; then
    "$gradle_bin" -p platforms/android :app:assembleRelease :app:bundleRelease ${gradle_args[@]+"${gradle_args[@]}"}
    apk=platforms/android/app/build/outputs/apk/release/app-release.apk
    aab=platforms/android/app/build/outputs/bundle/release/app-release.aab

    "$bt/zipalign" -c -P 16 4 "$apk"
    "$bt/apksigner" verify --verbose "$apk"

    local_badging=$("$bt/aapt2" dump badging "$apk")
    echo "$local_badging" | grep -F "package: name='com.retrobox'" >/dev/null
    if echo "$local_badging" | grep -F 'application-debuggable' >/dev/null; then
        echo "Release APK unexpectedly marked debuggable" >&2
        exit 1
    fi
    if ! "$bt/aapt2" dump xmltree "$apk" --file AndroidManifest.xml | grep -E 'android:allowBackup\(.*\)=false$' >/dev/null; then
        echo "Release AndroidManifest missing allowBackup=false" >&2
        exit 1
    fi
    echo "$local_badging" | grep -F "application-icon" >/dev/null
    verify_archive "$apk" "" 1
    verify_archive "$aab" "base/" 1

    # Verify AAB core layout, native debug symbols, and optional CLI bundletool validation.
    unzip -tq "$aab" \
        'BundleConfig.pb' \
        'base/manifest/AndroidManifest.xml' \
        'base/resources.pb' \
        'base/dex/classes.dex' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libretrobox_android.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libfceumm_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.obfuscation/proguard.map'
    if command -v bundletool >/dev/null 2>&1; then
        bundletool validate --bundle="$aab"
    fi

    rel_out="$tools/release-artifacts"
    mkdir -p "$rel_out"
    cp -f platforms/android/app/build/outputs/mapping/release/mapping.txt "$rel_out/mapping.txt"
    cp -f platforms/android/app/build/outputs/native-debug-symbols/release/native-debug-symbols.zip "$rel_out/native-debug-symbols.zip"
    cp -f "$apk" "$rel_out/app-release.apk"
    cp -f "$aab" "$rel_out/app-release.aab"
    wc -c "$apk" "$aab" "$rel_out/native-debug-symbols.zip"
else
    "$gradle_bin" -p platforms/android :app:assembleDebug :app:assembleDebugAndroidTest ${gradle_args[@]+"${gradle_args[@]}"}
    apk=platforms/android/app/build/outputs/apk/debug/app-debug.apk
    "$bt/zipalign" -c -P 16 4 "$apk"
    verify_archive "$apk" "" 0
    wc -c "$apk"
fi
