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
unsigned_ci=0
smoke=0
gradle_args=()
while [[ $# -gt 0 ]]; do
    case "$1" in
        --ci-smoke)
            smoke=1
            shift
            ;;
        --setup)
            setup_tools=1
            shift
            ;;
        --unsigned-ci)
            if [[ $release_mode == 1 ]]; then exit 2; fi
            unsigned_ci=1
            release_mode=1
            gradle_args+=(-PretroboxUnsignedCi)
            shift
            ;;
        --release)
            if [[ $unsigned_ci == 1 ]]; then exit 2; fi
            release_mode=1
            shift
            ;;
        *)
            gradle_args+=("$1")
            shift
            ;;
    esac
done

if [[ $smoke == 1 && $release_mode == 1 ]]; then
    echo "CI smoke and release are mutually exclusive" >&2
    exit 2
fi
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

    local cores=(
        fceumm gambatte mgba mednafen_pce stella2014 mednafen_wswan mednafen_ngp
        mupen64plus_next ppsspp pcsx_rearmed melonds snes9x genesis_plus_gx fbneo
        picodrive mednafen_saturn mednafen_pcfx mame2003_plus
        flycast dolphin citra
        pcsx2 cemu vita3k ruffle freej2me
    )
    if [[ $smoke == 1 ]]; then cores=(fceumm); fi
    local names=(retrobox_android)
    for core in "${cores[@]}"; do
        names+=("${core}_libretro")
    done

    for name in "${names[@]}"; do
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
    for core in "${cores[@]}"; do
        for symbol in retro_api_version retro_init retro_get_system_info retro_load_game retro_run retro_unload_game retro_deinit; do
            grep -E " T ${symbol}(@@[^ ]+)?$" "$tools/lib${core}_libretro.so.symbols"
        done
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
        "${prefix}assets/licenses/fceumm/build-fceumm.sh" \
        "${prefix}assets/licenses/fceumm/build.txt" \
        "${prefix}assets/licenses/fceumm/source.tgz"
    if [[ $smoke == 1 ]]; then return; fi
    unzip -tq "$archive" \
        "${prefix}assets/licenses/gambatte/COPYING" \
        "${prefix}assets/licenses/gambatte/build-cores-android.sh" \
        "${prefix}assets/licenses/gambatte/source.tgz" \
        "${prefix}assets/licenses/mgba/LICENSE" \
        "${prefix}assets/licenses/mgba/build-cores-android.sh" \
        "${prefix}assets/licenses/mgba/source.tgz" \
        "${prefix}assets/licenses/mednafen_pce/COPYING" \
        "${prefix}assets/licenses/mednafen_pce/build-cores-android.sh" \
        "${prefix}assets/licenses/mednafen_pce/source.tgz" \
        "${prefix}assets/licenses/stella2014/license.txt" \
        "${prefix}assets/licenses/stella2014/build-cores-android.sh" \
        "${prefix}assets/licenses/stella2014/source.tgz" \
        "${prefix}assets/licenses/mednafen_wswan/COPYING" \
        "${prefix}assets/licenses/mednafen_wswan/build-cores-android.sh" \
        "${prefix}assets/licenses/mednafen_wswan/source.tgz" \
        "${prefix}assets/licenses/mednafen_ngp/COPYING" \
        "${prefix}assets/licenses/mednafen_ngp/build-cores-android.sh" \
        "${prefix}assets/licenses/mednafen_ngp/source.tgz" \
        "${prefix}assets/licenses/mupen64plus_next/LICENSE" \
        "${prefix}assets/licenses/mupen64plus_next/build-cores-android.sh" \
        "${prefix}assets/licenses/mupen64plus_next/source.tgz" \
        "${prefix}assets/licenses/ppsspp/LICENSE.TXT" \
        "${prefix}assets/licenses/ppsspp/COPYING.GPLv2" \
        "${prefix}assets/licenses/ppsspp/COPYING.LGPLv2.1" \
        "${prefix}assets/licenses/ppsspp/SUBMODULES.txt" \
        "${prefix}assets/licenses/ppsspp/build-cores-android.sh" \
        "${prefix}assets/licenses/ppsspp/source.tgz" \
        "${prefix}assets/licenses/pcsx_rearmed/COPYING" \
        "${prefix}assets/licenses/pcsx_rearmed/lightrec-COPYING" \
        "${prefix}assets/licenses/pcsx_rearmed/libchdr-LICENSE.txt" \
        "${prefix}assets/licenses/pcsx_rearmed/SUBMODULES.txt" \
        "${prefix}assets/licenses/pcsx_rearmed/build-cores-android.sh" \
        "${prefix}assets/licenses/pcsx_rearmed/source.tgz" \
        "${prefix}assets/licenses/melonds/LICENSE" \
        "${prefix}assets/licenses/melonds/license_dolphin.txt" \
        "${prefix}assets/licenses/melonds/build-cores-android.sh" \
        "${prefix}assets/licenses/melonds/source.tgz" \
        "${prefix}assets/licenses/snes9x/LICENSE" \
        "${prefix}assets/licenses/snes9x/snes_ntsc-license.txt" \
        "${prefix}assets/licenses/snes9x/build-cores-android.sh" \
        "${prefix}assets/licenses/snes9x/source.tgz" \
        "${prefix}assets/licenses/genesis_plus_gx/LICENSE.txt" \
        "${prefix}assets/licenses/genesis_plus_gx/build-cores-android.sh" \
        "${prefix}assets/licenses/genesis_plus_gx/source.tgz" \
        "${prefix}assets/licenses/fbneo/license.txt" \
        "${prefix}assets/licenses/fbneo/ymfm_LICENSE.txt" \
        "${prefix}assets/licenses/fbneo/fbneo-neomahjong-dip-offset.patch" \
        "${prefix}assets/licenses/fbneo/build-cores-android.sh" \
        "${prefix}assets/licenses/fbneo/source.tgz" \
        "${prefix}assets/licenses/picodrive/COPYING" \
        "${prefix}assets/licenses/picodrive/SUBMODULES.txt" \
        "${prefix}assets/licenses/picodrive/build-cores-android.sh" \
        "${prefix}assets/licenses/picodrive/source.tgz" \
        "${prefix}assets/licenses/mednafen_saturn/COPYING" \
        "${prefix}assets/licenses/mednafen_saturn/build-cores-android.sh" \
        "${prefix}assets/licenses/mednafen_saturn/source.tgz" \
        "${prefix}assets/licenses/mednafen_pcfx/COPYING" \
        "${prefix}assets/licenses/mednafen_pcfx/build-cores-android.sh" \
        "${prefix}assets/licenses/mednafen_pcfx/source.tgz" \
        "${prefix}assets/licenses/mame2003_plus/LICENSE.md" \
        "${prefix}assets/licenses/mame2003_plus/build-cores-android.sh" \
        "${prefix}assets/licenses/mame2003_plus/source.tgz" \
        "${prefix}assets/licenses/flycast/LICENSE" \
        "${prefix}assets/licenses/flycast/SUBMODULES.txt" \
        "${prefix}assets/licenses/flycast/build-cores-android.sh" \
        "${prefix}assets/licenses/flycast/source.tgz" \
        "${prefix}assets/licenses/dolphin/COPYING" \
        "${prefix}assets/licenses/dolphin/SUBMODULES.txt" \
        "${prefix}assets/licenses/dolphin/build-cores-android.sh" \
        "${prefix}assets/licenses/dolphin/source.tgz" \
        "${prefix}assets/licenses/citra/license.txt" \
        "${prefix}assets/licenses/citra/SUBMODULES.txt" \
        "${prefix}assets/licenses/citra/citra-libretro-macos-vulkan.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-queue.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-validation.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-savestate.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-devicelost.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-d16rg8.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-swshaders.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-reload3ds.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-resscale.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-hwasync.patch" \
        "${prefix}assets/licenses/citra/citra-libretro-syncpresent.patch" \
        "${prefix}assets/licenses/citra/build-cores-android.sh" \
        "${prefix}assets/licenses/citra/source.tgz" \
        "${prefix}assets/licenses/pcsx2/COPYING.GPLv3" \
        "${prefix}assets/licenses/pcsx2/build-cores-android.sh" \
        "${prefix}assets/licenses/pcsx2/source.tgz" \
        "${prefix}assets/licenses/cemu/LICENSE.txt" \
        "${prefix}assets/licenses/cemu/SUBMODULES.txt" \
        "${prefix}assets/licenses/cemu/cemu-libretro-04-addon-titles.patch" \
        "${prefix}assets/licenses/cemu/cemu-libretro-06-runtime-mods.patch" \
        "${prefix}assets/licenses/cemu/cemu-libretro-07-shader-warmup.patch" \
        "${prefix}assets/licenses/cemu/cemu-libretro-08-android-perf.patch" \
        "${prefix}assets/licenses/cemu/build-cores-android.sh" \
        "${prefix}assets/licenses/cemu/source.tgz" \
        "${prefix}assets/licenses/vita3k/COPYING.txt" \
        "${prefix}assets/licenses/vita3k/SUBMODULES.txt" \
        "${prefix}assets/licenses/vita3k/vita3k-libretro-android.patch" \
        "${prefix}assets/licenses/vita3k/build-cores-android.sh" \
        "${prefix}assets/licenses/vita3k/source.tgz" \
        "${prefix}assets/licenses/ruffle/LICENSE.txt" \
        "${prefix}assets/licenses/ruffle/ruffle-libretro-wgpu-core-vulkan.patch" \
        "${prefix}assets/licenses/ruffle/ruffle-libretro-navigator.patch" \
        "${prefix}assets/licenses/ruffle/ruffle-libretro-audio.patch" \
        "${prefix}assets/licenses/ruffle/ruffle-libretro-android.patch" \
        "${prefix}assets/licenses/ruffle/build-cores-android.sh" \
        "${prefix}assets/licenses/ruffle/source.tgz" \
        "${prefix}assets/licenses/freej2me/LICENSE" \
        "${prefix}assets/licenses/freej2me/freej2me-jdk9-compat.patch" \
        "${prefix}assets/licenses/freej2me/freej2me-android.patch" \
        "${prefix}assets/licenses/freej2me/build-cores-android.sh" \
        "${prefix}assets/licenses/freej2me/source.tgz" \
        "${prefix}assets/freej2me/freej2me-android.dex" \
        "${prefix}assets/dolphin-emu/Sys/totaldb.dsy" \
        "${prefix}assets/dolphin-emu/Sys/codehandler.bin" \
        "${prefix}assets/freebios/bios7.bin" \
        "${prefix}assets/freebios/bios9.bin" \
        "${prefix}assets/freebios/README.txt" \
        "${prefix}assets/licenses/freebios-README.txt" \
        "${prefix}assets/PPSSPP/assets/ppge_atlas.zim" \
        "${prefix}assets/PPSSPP/assets/ppge_atlas.meta" \
        "${prefix}assets/PPSSPP/assets/flash0/font/jpn0.pgf" \
        "${prefix}assets/licenses/RetroBox-LICENSE" \
        "${prefix}assets/licenses/THIRD_PARTY.md" \
        "${prefix}assets/licenses/PRIVACY.md" \
        "${prefix}assets/licenses/NES_CORE.md" \
        "${prefix}assets/licenses/CORES.md" \
        "${prefix}assets/licenses/build-android.sh" \
        "${prefix}assets/licenses/build-cores-android.sh"
}

mkdir -p "$tools"

if [[ $release_mode == 1 ]]; then
    "$gradle_bin" -p platforms/android :app:assembleRelease :app:bundleRelease ${gradle_args[@]+"${gradle_args[@]}"}
    apk=platforms/android/app/build/outputs/apk/release/app-release.apk
    if [[ $unsigned_ci == 1 ]]; then apk="${apk%.apk}-unsigned.apk"; fi
    aab=platforms/android/app/build/outputs/bundle/release/app-release.aab

    "$bt/zipalign" -c -P 16 4 "$apk"
    if [[ $unsigned_ci == 0 ]]; then "$bt/apksigner" verify --verbose "$apk"; fi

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
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libgambatte_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmgba_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmednafen_pce_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libstella2014_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmednafen_wswan_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmednafen_ngp_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmupen64plus_next_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libppsspp_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libpcsx_rearmed_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmelonds_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libsnes9x_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libgenesis_plus_gx_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libfbneo_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libpicodrive_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmednafen_saturn_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmednafen_pcfx_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libmame2003_plus_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libflycast_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libdolphin_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libcitra_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libpcsx2_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libcemu_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libvita3k_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libruffle_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.debugsymbols/arm64-v8a/libfreej2me_libretro.so.dbg' \
        'BUNDLE-METADATA/com.android.tools.build.obfuscation/proguard.map'
    if command -v bundletool >/dev/null 2>&1; then
        bundletool validate --bundle="$aab"
    fi

    rel_out="$tools/release-artifacts"
    if [[ $unsigned_ci == 1 ]]; then rel_out="$tools/unsigned-artifacts"; fi
    mkdir -p "$rel_out"
    cp -f platforms/android/app/build/outputs/mapping/release/mapping.txt "$rel_out/mapping.txt"
    cp -f platforms/android/app/build/outputs/native-debug-symbols/release/native-debug-symbols.zip "$rel_out/native-debug-symbols.zip"
    cp -f "$apk" "$rel_out/"
    cp -f "$aab" "$rel_out/app-release.aab"
    wc -c "$apk" "$aab" "$rel_out/native-debug-symbols.zip"
else
    build=platforms/android/app/build
    if [[ $smoke == 1 ]]; then
        gradle_args+=(-PretroboxCiSmoke)
        build="$build/ci-smoke"
    fi
    "$gradle_bin" -p platforms/android :app:assembleDebug :app:assembleDebugAndroidTest ${gradle_args[@]+"${gradle_args[@]}"}
    apk="$build/outputs/apk/debug/app-debug.apk"
    "$bt/apksigner" verify "$apk"
    "$bt/apksigner" verify "$build/outputs/apk/androidTest/debug/app-debug-androidTest.apk"
    "$bt/zipalign" -c -P 16 4 "$apk"
    verify_archive "$apk" "" 0
    wc -c "$apk"
fi
