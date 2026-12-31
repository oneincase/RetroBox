#!/usr/bin/env bash
# Build pinned upstream Libretro ARM64 cores for Android (api-26, 16 KiB aligned, static STL).
# Usage: build-cores-android.sh <jni_output_dir> <assets_output_dir> [core_id...]
# No ROM or BIOS is fetched. Licenses, exact commit tarballs, and build scripts are archived into assets/licenses/.
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$script_dir/../.." && pwd)
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$root/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/build-cores-android.sh" ]]; then
    exec bash "$_core_repo/scripts/build-cores-android.sh" "$@"
  fi
fi
out=${1:?output jniLibs parent directory (e.g. build/jniLibs)}
assets=${2:?assets directory (for licenses/<core>)}
shift 2

: "${ANDROID_NDK_HOME:?ANDROID_NDK_HOME must point to Android NDK 30.0.16248370}"
llvm_bin=$(dirname "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin/llvm-strip)
host_tag=$(basename "$(dirname "$llvm_bin")")
toolchain_cmake="$ANDROID_NDK_HOME/build/cmake/android.toolchain.cmake"
jobs=${JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || nproc 2>/dev/null || echo 4)}

mkdir -p "$out/arm64-v8a" "$assets/licenses"
out=$(cd "$out" && pwd)
assets=$(cd "$assets" && pwd)

# Check if explicit core filter passed, else build all supported Android cores.
if [[ $# -gt 0 ]]; then
    want=("$@")
else
    want=(
        fceumm gambatte mgba mednafen_pce stella2014 mednafen_wswan mednafen_ngp
        mupen64plus_next ppsspp pcsx_rearmed melonds snes9x genesis_plus_gx fbneo
        picodrive mednafen_saturn mednafen_pcfx mame2003_plus
        flycast dolphin citra
        pcsx2 cemu vita3k ruffle freej2me
    )
fi

mkdir -p "$assets/freebios"
cp -f \
    "$root/platforms/macos/freebios/bios7.bin" \
    "$root/platforms/macos/freebios/bios9.bin" \
    "$root/platforms/macos/freebios/README.txt" \
    "$assets/freebios/"
cp -f "$root/platforms/macos/freebios/README.txt" "$assets/licenses/freebios-README.txt"

fetch_source() {
    local name=$1 repo=$2 rev=$3 sha=$4
    local work="$root/target/android-tools/$name-$rev"
    mkdir -p "$work"
    if [[ ! -f "$work/source.tar.gz" ]]; then
        local url="https://codeload.github.com/$repo/tar.gz/$rev"
        curl -fsSL --retry 3 "$url" -o "$work/source.part"
        echo "$sha  $work/source.part" | shasum -a 256 -c -
        mv "$work/source.part" "$work/source.tar.gz"
    fi
    echo "$sha  $work/source.tar.gz" | shasum -a 256 -c -
}

build_ndk_make_core() {
    local name=$1 repo=$2 rev=$3 sha=$4 license_files=$5 extra_flags=$6 subdir=${7:-.}
    fetch_source "$name" "$repo" "$rev" "$sha"
    local work="$root/target/android-tools/$name-$rev"
    local lic_dir="$assets/licenses/$name"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    (
        cd "$build/$subdir"
        # Ensure clean zlib K&R/fdopen compatibility and 16 KiB LOAD alignment if embedded zlib exists.
        if [[ -f deps/zlib-1.2.11/zutil.c ]]; then
            sed -i.bak -e 's/const char \* ZEXPORT zError(err)/const char * ZEXPORT zError(int err)/' \
                -e '/^const char \* ZEXPORT zError(int err)$/{n;/^    int err;$/d;}' deps/zlib-1.2.11/zutil.c
            rm -f deps/zlib-1.2.11/zutil.c.bak
        fi
        # shellcheck disable=SC2086
        "$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk \
            -j"$jobs" --no-print-directory APP_ABI=arm64-v8a APP_PLATFORM=android-26 \
            APP_STL=c++_static APP_LDFLAGS="-Wl,-z,max-page-size=16384" \
            GIT_VERSION=" ${rev:0:10}" V=0 $extra_flags

        local target_so="lib${name}_libretro.so"
        local unstripped_so="obj/local/arm64-v8a/libretro.so"
        local stripped_so="libs/arm64-v8a/libretro.so"
        if [[ ! -f "$unstripped_so" && -f obj/local/arm64-v8a/liblibretro.so ]]; then
            unstripped_so="obj/local/arm64-v8a/liblibretro.so"
            stripped_so="libs/arm64-v8a/liblibretro.so"
        fi
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 && -f "$unstripped_so" ]]; then
            cp "$unstripped_so" "$out/arm64-v8a/$target_so"
        else
            cp "$stripped_so" "$out/arm64-v8a/$target_so"
        fi
    )
    for lic in $license_files; do
        cp "$build/$lic" "$lic_dir/"
    done
    cp "$script_dir/build-cores-android.sh" "$work/source.tar.gz" "$lic_dir/"
    mv "$lic_dir/source.tar.gz" "$lic_dir/source.tgz"
}

build_gambatte() {
    local rev="5ab5012179b54dd2f8c142f324d3e714c98cecac"
    local sha="a3191daedd1f7f27b5f6ccd5a298ef1829083a0599f340eeee968907836102c3"
    fetch_source "gambatte" "libretro/Gambatte-libretro" "$rev" "$sha"
    local work="$root/target/android-tools/gambatte-$rev"
    local lic_dir="$assets/licenses/gambatte"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    local cc="$llvm_bin/aarch64-linux-android26-clang"
    local cxx="$llvm_bin/aarch64-linux-android26-clang++"
    local ar="$llvm_bin/llvm-ar"
    local dbg_flag=""
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        dbg_flag="-g"
    fi
    (
        cd "$build"
        make -f Makefile.libretro -j"$jobs" platform=unix HAVE_NETWORK=0 \
            CC="$cc $dbg_flag" CXX="$cxx $dbg_flag -DGIT_VERSION='\" ${rev:0:10}\"'" AR="$ar" \
            LIBS="-static-libstdc++ -Wl,-z,max-page-size=16384"
        local dst="$out/arm64-v8a/libgambatte_libretro.so"
        cp gambatte_libretro.so "$dst"
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
            "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
        fi
        cp COPYING "$lic_dir/"
    )
    cp "$script_dir/build-cores-android.sh" "$work/source.tar.gz" "$lic_dir/"
    mv "$lic_dir/source.tar.gz" "$lic_dir/source.tgz"
}

build_mgba() {
    local rev="0756cfb071bf1031b60777cfa02efa360a015c32"
    local sha="c4364e8f998c265d6af75362185ffb55cd2903aa2b951d86e2bee8b0d21034f8"
    fetch_source "mgba" "libretro/mgba" "$rev" "$sha"
    local work="$root/target/android-tools/mgba-$rev"
    local lic_dir="$assets/licenses/mgba"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    local btype="Release"
    local cflags="-Wno-error=incompatible-pointer-types"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        btype="RelWithDebInfo"
        cflags="$cflags -g"
    fi
    cmake -G Ninja -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DCMAKE_BUILD_TYPE="$btype" \
        -DCMAKE_C_FLAGS="$cflags" \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384" \
        -DBUILD_LIBRETRO=ON \
        -DSKIP_LIBRARY=ON \
        -DDISABLE_DEPS=ON \
        -DBUILD_LTO=OFF \
        -DBUILD_GL=OFF \
        -DBUILD_GLES2=OFF \
        -DBUILD_GLES3=OFF \
        -DUSE_EPOXY=OFF \
        -DENABLE_DEBUGGERS=OFF \
        -DENABLE_GDB_STUB=OFF \
        -DGIT_COMMIT="${rev:0:10}" \
        >/dev/null
    cmake --build "$build/build-android" -j"$jobs" --target mgba_libretro
    local dst="$out/arm64-v8a/libmgba_libretro.so"
    cp "$build/build-android/mgba_libretro.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi
    cp "$build/LICENSE" "$lic_dir/"
    cp "$script_dir/build-cores-android.sh" "$work/source.tar.gz" "$lic_dir/"
    mv "$lic_dir/source.tar.gz" "$lic_dir/source.tgz"
}

build_mupen64plus_next() {
    local rev="8623e490a8773fcb6c10f424cebbdb0ac44e88ea"
    local sha="8a1221f45668effab37a0d1cf70585e8eb5b0402637c1dafbed9b6893f0c3533"
    fetch_source "mupen64plus_next" "libretro/mupen64plus-libretro-nx" "$rev" "$sha"
    local work="$root/target/android-tools/mupen64plus_next-$rev"
    local lic_dir="$assets/licenses/mupen64plus_next"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    (
        cd "$build/libretro"
        "$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk \
            -j"$jobs" --no-print-directory APP_ABI=arm64-v8a APP_PLATFORM=android-26 \
            APP_STL=c++_static APP_LDFLAGS="-Wl,-z,max-page-size=16384" \
            STRINGS="$llvm_bin/llvm-strings" GLES3=1 GIT_VERSION=" ${rev:0:10}" V=0
        local dst="$out/arm64-v8a/libmupen64plus_next_libretro.so"
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 && -f obj/local/arm64-v8a/libretro.so ]]; then
            cp obj/local/arm64-v8a/libretro.so "$dst"
        else
            cp libs/arm64-v8a/libretro.so "$dst"
        fi
    )
    cp "$build/LICENSE" "$lic_dir/"
    cp "$script_dir/build-cores-android.sh" "$work/source.tar.gz" "$lic_dir/"
    mv "$lic_dir/source.tar.gz" "$lic_dir/source.tgz"
}

build_ppsspp() {
    local rev="7b4ddb426bbe9e287bb7f19b0cfaebb4ea0d41d8"
    local sha="b380a0d44adc663741366eb76085383add0d11ef99e7be08d60ed8071f77f352"
    fetch_source "ppsspp" "libretro/ppsspp" "$rev" "$sha"
    local work="$root/target/android-tools/ppsspp-$rev"
    local lic_dir="$assets/licenses/ppsspp"
    mkdir -p "$lic_dir" "$assets/PPSSPP"

    local cache="$work/src-cache"
    if [[ ! -f "$cache/ffmpeg/android/arm64/lib/libavcodec.a" ]]; then
        rm -rf "$cache"
        git clone --depth=1 --no-checkout https://github.com/libretro/ppsspp.git "$cache"
        git -C "$cache" fetch --depth=1 origin "$rev"
        git -C "$cache" checkout "$rev"
        git -C "$cache" submodule update --init --depth=1 \
            ffmpeg ext/armips ext/glslang ext/SPIRV-Cross ext/rapidjson \
            assets/lang ext/native/tools/prebuilt
    fi

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -cf - -C "$cache" --exclude=".git*" --exclude="build-*" --exclude="pspautotests" --exclude="dx9sdk" . \
        | tar -xf - -C "$build"

    python3 - "$build" <<'PY'
import pathlib, sys
root = pathlib.Path(sys.argv[1])
p1 = root / "ext/native/gfx_es2/draw_text.cpp"
p1.write_text(p1.read_text().replace(
    "#elif PPSSPP_PLATFORM(ANDROID)",
    "#elif PPSSPP_PLATFORM(ANDROID) && !defined(__LIBRETRO__)",
))
p2 = root / "ext/native/gfx_es2/draw_text_android.cpp"
p2.write_text(p2.read_text().replace(
    "#if PPSSPP_PLATFORM(ANDROID)",
    "#if PPSSPP_PLATFORM(ANDROID) && !defined(__LIBRETRO__)",
))
p3 = root / "libretro/libretro.cpp"
s3 = p3.read_text()
if "android/api-level.h" not in s3:
    api_hdr = '#include "libretro/libretro.h"\n'
    assert api_hdr in s3, "libretro.h include missing in libretro.cpp"
    s3 = s3.replace(
        api_hdr,
        '#ifdef __ANDROID__\n#include <android/api-level.h>\n#endif\n' + api_hdr,
        1,
    )
if "SYSPROP_SYSTEMVERSION" not in s3:
    sysver_anchor = "\tcase SYSPROP_AUDIO_SAMPLE_RATE:\n\t\treturn SAMPLERATE;\n"
    assert sysver_anchor in s3, "SYSPROP_AUDIO_SAMPLE_RATE case missing in libretro.cpp"
    s3 = s3.replace(
        sysver_anchor,
        sysver_anchor
        + "#ifdef __ANDROID__\n\tcase SYSPROP_SYSTEMVERSION:\n\t\treturn android_get_device_api_level();\n#endif\n",
        1,
    )
stub = (
    "void System_InputBoxGetString(const std::string &title, const std::string &defaultValue, "
    "std::function<void(bool, const std::string &)> cb) { cb(false, defaultValue); }\n"
)
if "System_InputBoxGetString" not in s3:
    assert "bool System_InputBoxGetWString" in s3, "System_InputBoxGetWString missing"
    s3 = s3.replace("bool System_InputBoxGetWString", stub + "bool System_InputBoxGetWString", 1)
if "g_Config.bIgnoreBadMemAccess" not in s3:
    cfg_anchor = "\tg_Config.bEnableLogging = true;\n"
    assert cfg_anchor in s3, "g_Config.bEnableLogging anchor missing in libretro.cpp"
    s3 = s3.replace(cfg_anchor, cfg_anchor + "\tg_Config.bIgnoreBadMemAccess = true;\n", 1)
init_guard_anchor = "\tcheck_variables(PSP_CoreParameter());\n"
assert init_guard_anchor in s3, "check_variables anchor missing in libretro.cpp"
s3 = s3.replace(
    init_guard_anchor,
    "\tif (!PSP_IsInited()) {\n\t\treturn;\n\t}\n\n" + init_guard_anchor,
    1,
)
stop_anchor = (
    "void EmuThreadStop() {\n"
    "\tif (emuThreadState != EmuThreadState::RUNNING) {\n"
    "\t\treturn;\n"
    "\t}\n"
)
assert stop_anchor in s3, "EmuThreadStop anchor missing in libretro.cpp"
s3 = s3.replace(
    stop_anchor,
    "void EmuThreadStop() {\n"
    "\tif (emuThreadState != EmuThreadState::RUNNING && emuThreadState != EmuThreadState::PAUSED\n"
    "\t    && emuThreadState != EmuThreadState::PAUSE_REQUESTED && emuThreadState != EmuThreadState::START_REQUESTED) {\n"
    "\t\treturn;\n"
    "\t}\n",
    1,
)
state_anchor = (
    "size_t retro_serialize_size(void) {\n"
    "\t// TODO: Libretro API extension to use the savestate queue\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadPause();\n"
    "\t}\n\n"
    "\tSaveState::SaveStart state;\n"
    "\treturn (CChunkFileReader::MeasurePtr(state) + 0x800000) & ~0x7FFFFF; // We don't unpause intentionally\n"
    "}\n\n"
    "bool retro_serialize(void *data, size_t size) {\n"
    "\t// TODO: Libretro API extension to use the savestate queue\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadPause(); // Does nothing if already paused\n"
    "\t}\n\n"
    "\tSaveState::SaveStart state;\n"
    "\tassert(CChunkFileReader::MeasurePtr(state) <= size);\n"
    "\tbool retVal = CChunkFileReader::SavePtr((u8 *)data, state) == CChunkFileReader::ERROR_NONE;\n\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadStart();\n"
    "\t\tsleep_ms(4);\n"
    "\t}\n\n"
    "\treturn retVal;\n"
    "}\n\n"
    "bool retro_unserialize(const void *data, size_t size) {\n"
    "\t// TODO: Libretro API extension to use the savestate queue\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadPause(); // Does nothing if already paused\n"
    "\t}\n\n"
    "\tSaveState::SaveStart state;\n"
    "\tbool retVal = CChunkFileReader::LoadPtr((u8 *)data, state) == CChunkFileReader::ERROR_NONE;\n\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadStart();\n"
    "\t\tsleep_ms(4);\n"
    "\t}\n\n"
    "\treturn retVal;\n"
    "}\n"
)
assert state_anchor in s3, "retro_serialize block missing in libretro.cpp"
state_patched = (
    "static bool EnsurePspInitedForState(void) {\n"
    "\tif (PSP_IsIniting()) {\n"
    "\t\tstd::string error_string;\n"
    "\t\twhile (!PSP_InitUpdate(&error_string)) {\n"
    "\t\t\tsleep_ms(4);\n"
    "\t\t}\n"
    "\t}\n"
    "\treturn PSP_IsInited();\n"
    "}\n\n"
    "size_t retro_serialize_size(void) {\n"
    "\tif (!EnsurePspInitedForState()) {\n"
    "\t\treturn 0;\n"
    "\t}\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadPause();\n"
    "\t}\n\n"
    "\tSaveState::SaveStart state;\n"
    "\treturn (CChunkFileReader::MeasurePtr(state) + 0x800000) & ~0x7FFFFF;\n"
    "}\n\n"
    "bool retro_serialize(void *data, size_t size) {\n"
    "\tif (!EnsurePspInitedForState()) {\n"
    "\t\treturn false;\n"
    "\t}\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadPause();\n"
    "\t}\n\n"
    "\tSaveState::SaveStart state;\n"
    "\tassert(CChunkFileReader::MeasurePtr(state) <= size);\n"
    "\tbool retVal = CChunkFileReader::SavePtr((u8 *)data, state) == CChunkFileReader::ERROR_NONE;\n\n"
    "\tif (useEmuThread && emuThreadState == EmuThreadState::PAUSED) {\n"
    "\t\tEmuThreadStart();\n"
    "\t\tsleep_ms(4);\n"
    "\t}\n\n"
    "\treturn retVal;\n"
    "}\n\n"
    "bool retro_unserialize(const void *data, size_t size) {\n"
    "\tif (!EnsurePspInitedForState()) {\n"
    "\t\treturn false;\n"
    "\t}\n"
    "\tif (useEmuThread) {\n"
    "\t\tEmuThreadPause();\n"
    "\t}\n\n"
    "\tSaveState::SaveStart state;\n"
    "\tbool retVal = CChunkFileReader::LoadPtr((u8 *)data, state) == CChunkFileReader::ERROR_NONE;\n\n"
    "\tif (useEmuThread && emuThreadState == EmuThreadState::PAUSED) {\n"
    "\t\tEmuThreadStart();\n"
    "\t\tsleep_ms(4);\n"
    "\t}\n\n"
    "\treturn retVal;\n"
    "}\n"
)
s3 = s3.replace(state_anchor, state_patched, 1)
p3.write_text(s3)

p4 = root / "Common/MemArenaAndroid.cpp"
s4 = p4.read_text()
old_ashmem = (
    "\tif (System_GetPropertyInt(SYSPROP_SYSTEMVERSION) >= 26) {\n"
    "\t\tfd = ashmem_create_region(name, size);\n"
    "\t} else {\n"
    "\t\tfd = legacy_ashmem_create_region(name, size);\n"
    "\t}"
)
assert old_ashmem in s4, "GrabLowMemSpace ashmem block missing in MemArenaAndroid.cpp"
s4 = s4.replace(
    old_ashmem,
    "\tfd = ashmem_create_region(name, size);\n"
    "\tif (fd < 0 && System_GetPropertyInt(SYSPROP_SYSTEMVERSION) < 26) {\n"
    "\t\tfd = legacy_ashmem_create_region(name, size);\n"
    "\t}",
    1,
)
old_mmap = "\tvoid *base = mmap(0, EIGHT_GIGS, PROT_READ | PROT_WRITE, MAP_ANON | MAP_SHARED, -1, 0);\n\tif (base) {"
assert old_mmap in s4, "Find4GBBase mmap block missing in MemArenaAndroid.cpp"
s4 = s4.replace(
    old_mmap,
    "\tvoid *base = mmap(0, EIGHT_GIGS, PROT_READ | PROT_WRITE, MAP_ANON | MAP_SHARED, -1, 0);\n\tif (base && base != MAP_FAILED) {",
    1,
)
p4.write_text(s4)

p5 = root / "Core/HLE/sceKernelModule.cpp"
s5 = p5.read_text()
old_libent = (
    "\tconst u32_le *entPos = (u32_le *)Memory::GetPointer(modinfo->libent);\n"
    "\tconst u32_le *entEnd = (u32_le *)Memory::GetPointer(modinfo->libentend);"
)
assert old_libent in s5, "KernelExportModuleFuncs libent block missing in sceKernelModule.cpp"
s5 = s5.replace(
    old_libent,
    "\tconst u32_le *entPos = (modinfo->libent != 0 && modinfo->libent < modinfo->libentend)\n"
    "\t\t? (const u32_le *)Memory::GetPointer(modinfo->libent)\n"
    "\t\t: nullptr;\n"
    "\tconst u32_le *entEnd = entPos ? (const u32_le *)Memory::GetPointer(modinfo->libentend) : nullptr;",
    1,
)
p5.write_text(s5)
PY

    local btype="Release"
    local cflags="-DHAVE_UNISTD_H -include unistd.h"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        btype="RelWithDebInfo"
        cflags="$cflags -g"
    fi
    cmake -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DCMAKE_C_FLAGS="$cflags" \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DANDROID=ON \
        -DARM64=ON \
        -DLIBRETRO=ON \
        -DUSING_GLES2=ON \
        -DUSE_SYSTEM_FFMPEG=OFF \
        -DCMAKE_BUILD_TYPE="$btype" \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384" \
        >/dev/null
    cmake --build "$build/build-android" -j"$jobs" --target ppsspp_libretro

    local dst="$out/arm64-v8a/libppsspp_libretro.so"
    cp "$build/build-android/ppsspp_libretro_android.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi

    rm -rf "$assets/PPSSPP/assets"
    cp -R "$build/assets" "$assets/PPSSPP/assets"

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" \
            --exclude="build-android" \
            --exclude="ext/discord-rpc" \
            --exclude="ffmpeg/Windows*" \
            --exclude="ffmpeg/macosx" \
            --exclude="ffmpeg/linux" \
            --exclude="ffmpeg/ios" \
            --exclude="ffmpeg/blackberry" \
            --exclude="ffmpeg/symbian" \
            --exclude="ffmpeg/wiiu" \
            --exclude="ffmpeg/android/armv7" \
            --exclude="ffmpeg/android/x86" \
            --exclude="ffmpeg/android/x86_64" \
            --exclude="ffmpeg/doc" \
            .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    cp "$build/LICENSE.TXT" "$build/ffmpeg/COPYING.GPLv2" "$build/ffmpeg/COPYING.LGPLv2.1" "$lic_dir/"
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_pcsx_rearmed() {
    local rev="e18c57469424764a191275868fa292da5899cb42"
    local sha="cab06e724c17d0b5122dcfa735d548f92fc5debc17a3a726ab792b8572024aff"
    fetch_source "pcsx_rearmed" "libretro/pcsx_rearmed" "$rev" "$sha"
    local work="$root/target/android-tools/pcsx_rearmed-$rev"
    local cache="$work/repo"
    local lic_dir="$assets/licenses/pcsx_rearmed"
    mkdir -p "$lic_dir"
    if [[ ! -d "$cache/.git" ]]; then
        rm -rf "$cache"
        git clone --no-checkout https://github.com/libretro/pcsx_rearmed.git "$cache"
    fi
    git -C "$cache" fetch --depth 1 origin "$rev"
    git -C "$cache" checkout -qf "$rev"
    git -C "$cache" submodule sync --recursive
    git -C "$cache" submodule update --init --recursive --depth 1

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" . | tar -xf - -C "$build"

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    (
        cd "$build"
        "$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk \
            -j"$jobs" --no-print-directory APP_ABI=arm64-v8a APP_PLATFORM=android-26 \
            APP_STL=c++_static APP_LDFLAGS="-Wl,-z,max-page-size=16384" \
            GIT_VERSION=" ${rev:0:10}" V=0
        local dst="$out/arm64-v8a/libpcsx_rearmed_libretro.so"
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 && -f obj/local/arm64-v8a/libretro.so ]]; then
            cp obj/local/arm64-v8a/libretro.so "$dst"
        else
            cp libs/arm64-v8a/libretro.so "$dst"
        fi
    )
    cp "$build/COPYING" "$lic_dir/COPYING"
    cp "$build/deps/lightrec/COPYING" "$lic_dir/lightrec-COPYING"
    cp "$build/deps/libchdr/LICENSE.txt" "$lic_dir/libchdr-LICENSE.txt"
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_melonds() {
    local rev="e67278ed388452bce6d41b54180d26065fd65e21"
    local sha="3133286d8df21cbff639f7cb6669ff4c36fa6c7e73e91c2dc7eeccb0305cccb2"
    fetch_source "melonds" "libretro/melonds" "$rev" "$sha"
    local work="$root/target/android-tools/melonds-$rev"
    local lic_dir="$assets/licenses/melonds"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    python3 - "$build/src/dolphin/CommonFuncs.cpp" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
# Android Bionic selects the GNU char* strerror_r signature alongside glibc.
s2 = s.replace("#if defined(__GLIBC__) &&", "#if (defined(__GLIBC__) || defined(__BIONIC__)) &&", 1)
assert s2 != s, "CommonFuncs.cpp strerror_r anchor missing"
open(p, "w").write(s2)
PY

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    (
        cd "$build"
        "$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk \
            -j"$jobs" --no-print-directory APP_ABI=arm64-v8a APP_PLATFORM=android-26 \
            APP_STL=c++_static APP_LDFLAGS="-Wl,-z,max-page-size=16384" \
            GIT_VERSION=" ${rev:0:10}" V=0
        local dst="$out/arm64-v8a/libmelonds_libretro.so"
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 && -f obj/local/arm64-v8a/libretro.so ]]; then
            cp obj/local/arm64-v8a/libretro.so "$dst"
        else
            cp libs/arm64-v8a/libretro.so "$dst"
        fi
    )
    cp "$build/LICENSE" "$lic_dir/LICENSE"
    cp "$build/src/dolphin/license_dolphin.txt" "$lic_dir/license_dolphin.txt"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_fbneo() {
    local rev="a559778bdc4566fe6fa6c27947a320200faf7778"
    local sha="7be409cbe4db22a36d32840c267d9db85f9d6466486be9c611b5032a62b38279"
    fetch_source "fbneo" "libretro/FBNeo" "$rev" "$sha"
    local work="$root/target/android-tools/fbneo-$rev"
    local lic_dir="$assets/licenses/fbneo"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    patch -d "$build" -p1 < "$script_dir/fbneo-neomahjong-dip-offset.patch"
    python3 - "$build/src/burner/libretro/Makefile" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
# Android bionic bundles pthread in libc; avoid linker error on -lpthread.
s2 = s.replace("\tLDFLAGS += -lpthread\n", "\t# Android bionic includes pthreads in libc\n", 1)
assert s2 != s, "FBNeo Makefile -lpthread anchor missing"
open(p, "w").write(s2)
PY

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    local dbg_flag=""
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        dbg_flag="-g1"
    fi
    (
        cd "$build/src/burner/libretro"
        local make_args=(
            platform=unix
            ENABLE_RECOMPILER_FRAMEWORK=0
            CC="$llvm_bin/aarch64-linux-android26-clang $dbg_flag"
            CXX="$llvm_bin/aarch64-linux-android26-clang++ $dbg_flag"
            AR="$llvm_bin/llvm-ar"
            RANLIB="$llvm_bin/llvm-ranlib"
            LIBS="-static-libstdc++ -Wl,-z,max-page-size=16384"
            GIT_VERSION=" ${rev:0:10}"
        )
        # Compile the large TMS57002 switch table with -O1 so LLVM finishes cleanly in ~1s.
        local tms_cmd
        tms_cmd=$(make -n "${make_args[@]}" ../../cpu/tms57002/tms57002.o | tail -n 1)
        sh -c "${tms_cmd//-O3/-O1}"
        make -j"$jobs" "${make_args[@]}"
        local dst="$out/arm64-v8a/libfbneo_libretro.so"
        cp fbneo_libretro.so "$dst"
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
            "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
        fi
    )
    cp "$build/src/license.txt" "$lic_dir/license.txt"
    cp "$build/src/burn/snd/ymfm_LICENSE.txt" "$lic_dir/ymfm_LICENSE.txt"
    cp "$script_dir/fbneo-neomahjong-dip-offset.patch" "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_picodrive() {
    local rev="dbdec263599e9aed2a845899ee7e2c32ee74ef0c"
    local work="$root/target/android-tools/picodrive-$rev"
    local cache="$work/repo"
    local lic_dir="$assets/licenses/picodrive"
    mkdir -p "$lic_dir"
    if [[ ! -d "$cache/.git" ]]; then
        rm -rf "$cache"
        git clone --no-checkout https://github.com/libretro/picodrive.git "$cache"
    fi
    git -C "$cache" fetch --depth 1 origin "$rev"
    git -C "$cache" checkout -qf "$rev"
    git -C "$cache" submodule sync --recursive
    git -C "$cache" submodule update --init --recursive --depth 1

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" . | tar -xf - -C "$build"

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    (
        cd "$build"
        "$ANDROID_NDK_HOME/ndk-build" -C jni NDK_PROJECT_PATH=.. APP_BUILD_SCRIPT=Android.mk \
            -j"$jobs" --no-print-directory APP_ABI=arm64-v8a APP_PLATFORM=android-26 \
            APP_STL=c++_static APP_LDFLAGS="-Wl,-z,max-page-size=16384" \
            GIT_VERSION=" ${rev:0:10}" V=0
        local dst="$out/arm64-v8a/libpicodrive_libretro.so"
        if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 && -f obj/local/arm64-v8a/libretro.so ]]; then
            cp obj/local/arm64-v8a/libretro.so "$dst"
        else
            cp libs/arm64-v8a/libretro.so "$dst"
        fi
    )
    cp "$build/COPYING" "$lic_dir/COPYING"
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_flycast() {
    local rev="b515623c6a88a10b76417891119cbe5c02faee23"
    local work="$root/target/android-tools/flycast-$rev"
    local cache="$work/repo"
    local lic_dir="$assets/licenses/flycast"
    mkdir -p "$lic_dir"
    if [[ ! -d "$cache/.git" ]] || [[ "$(git -C "$cache" rev-parse HEAD 2>/dev/null || true)" != "$rev" ]]; then
        if [[ ! -d "$cache/.git" ]]; then
            rm -rf "$cache"
            git clone --no-checkout https://github.com/flyinghead/flycast.git "$cache"
        fi
        git -C "$cache" fetch --depth 1 origin "$rev"
        git -C "$cache" checkout -qf "$rev"
        git -C "$cache" submodule sync --recursive
        git -C "$cache" submodule update --init --recursive --depth 1
    fi

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" . | tar -xf - -C "$build"

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    local btype="Release"
    local cflags="-Wno-error=incompatible-pointer-types"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        btype="RelWithDebInfo"
        cflags="$cflags -g"
    fi
    cmake -G Ninja -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DCMAKE_BUILD_TYPE="$btype" \
        -DCMAKE_C_FLAGS="$cflags" \
        -DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384" \
        -DLIBRETRO=ON \
        -DUSE_VULKAN=ON \
        -DUSE_OPENGL=ON \
        -DUSE_GLES=ON \
        -DUSE_HOST_LIBZIP=OFF \
        -DUSE_HOST_SDL=OFF \
        -DUSE_OPENMP=OFF \
        -DUSE_BREAKPAD=OFF \
        -DUSE_LUA=OFF \
        -DUSE_DISCORD=OFF \
        -DUSE_ALSA=OFF \
        -DUSE_PULSEAUDIO=OFF \
        -DENABLE_CTEST=OFF \
        >/dev/null
    cmake --build "$build/build-android" -j"$jobs" --target flycast_libretro

    local dst="$out/arm64-v8a/libflycast_libretro.so"
    cp "$build/build-android/flycast_libretro.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi
    cp "$build/LICENSE" "$lic_dir/LICENSE"
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_dolphin() {
    local rev="d53ba41be239378f32b449d3afb28ce0bd1baf8b"
    local work="$root/target/android-tools/dolphin-$rev"
    local cache="$work/repo"
    local lic_dir="$assets/licenses/dolphin"
    mkdir -p "$lic_dir" "$assets/dolphin-emu"
    if [[ ! -d "$cache/.git" ]] || [[ "$(git -C "$cache" rev-parse HEAD 2>/dev/null || true)" != "$rev" ]] || [[ ! -f "$cache/Externals/bzip2/bzip2/blocksort.c" ]]; then
        if [[ ! -d "$cache/.git" ]]; then
            rm -rf "$cache"
            git clone --no-checkout https://github.com/libretro/dolphin.git "$cache"
        fi
        git -C "$cache" fetch --depth 1 origin "$rev"
        git -C "$cache" checkout -qf "$rev"
        git -C "$cache" submodule sync --recursive
        git -C "$cache" submodule update --init --recursive --depth 1 \
            Externals/VulkanMemoryAllocator \
            Externals/Vulkan-Headers \
            Externals/bzip2/bzip2 \
            Externals/cpp-optparse/cpp-optparse \
            Externals/curl/curl \
            Externals/enet/enet \
            Externals/fmt/fmt \
            Externals/glslang/glslang \
            Externals/imgui/imgui \
            Externals/implot/implot \
            Externals/libadrenotools \
            Externals/libspng/libspng \
            Externals/lz4 \
            Externals/minizip-ng \
            Externals/pugixml/pugixml \
            Externals/SFML/SFML \
            Externals/spirv_cross/SPIRV-Cross \
            Externals/tinygltf/tinygltf \
            Externals/watcher/watcher \
            Externals/xxhash/xxHash \
            Externals/zlib-ng/zlib-ng \
            Externals/zstd/zstd
    fi

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" . | tar -xf - -C "$build"

    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    local btype="Release"
    local cflags=""
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        btype="RelWithDebInfo"
        cflags="-g"
    fi
    cmake -G Ninja -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DCMAKE_BUILD_TYPE="$btype" \
        -DCMAKE_C_FLAGS="$cflags" \
        -DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384" \
        -DLIBRETRO=ON \
        -DENABLE_QT=OFF \
        -DENABLE_NOGUI=OFF \
        -DENABLE_CLI_TOOL=OFF \
        -DENABLE_TESTS=OFF \
        -DENABLE_AUTOUPDATE=OFF \
        -DENABLE_ANALYTICS=OFF \
        -DENABLE_LLVM=OFF \
        -DENABLE_CUBEB=OFF \
        -DENABLE_SDL=OFF \
        -DENCODE_FRAMEDUMPS=OFF \
        -DUSE_SYSTEM_LIBS=OFF \
        -DUSE_UPNP=OFF \
        -DUSE_DISCORD_PRESENCE=OFF \
        -DUSE_MGBA=OFF \
        -DUSE_RETRO_ACHIEVEMENTS=OFF \
        -DENABLE_VULKAN=ON \
        -DENABLE_EGL=ON \
        >/dev/null
    cmake --build "$build/build-android" -j"$jobs" --target dolphin_libretro

    local dst="$out/arm64-v8a/libdolphin_libretro.so"
    local so_path
    so_path=$(find "$build/build-android" -maxdepth 3 -type f -name 'dolphin_libretro*.so' | head -n 1 || true)
    if [[ -z "$so_path" || ! -f "$so_path" ]]; then
        echo "Failed to locate built dolphin_libretro .so" >&2
        exit 1
    fi
    cp "$so_path" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi

    rm -rf "$assets/dolphin-emu/Sys"
    cp -R "$build/Data/Sys" "$assets/dolphin-emu/Sys"

    cp "$build/COPYING" "$lic_dir/COPYING"
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_citra() {
    local rev="ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3"
    local work="$root/target/android-tools/citra-$rev"
    local cache="$work/repo"
    local lic_dir="$assets/licenses/citra"
    mkdir -p "$lic_dir"
    if [[ ! -d "$cache/externals/dynarmic/src" ]]; then
        rm -rf "$cache"
        if [[ -d "$root/cores-src/citra-libretro/.git" ]] \
            && [[ "$(git -C "$root/cores-src/citra-libretro" rev-parse HEAD 2>/dev/null || true)" == "$rev" ]] \
            && [[ -d "$root/cores-src/citra-libretro/externals/dynarmic/src" ]]; then
            mkdir -p "$cache"
            tar -cf - -C "$root/cores-src/citra-libretro" --exclude="build-*" . | tar -xf - -C "$cache"
        else
            git clone --no-checkout https://github.com/libretro/citra.git "$cache"
            git -C "$cache" fetch --depth 1 origin "$rev"
            git -C "$cache" checkout -qf "$rev"
            git -C "$cache" submodule sync --recursive
            git -C "$cache" submodule update --init --recursive --depth 1
        fi
    fi
    if [[ -d "$cache/.git" ]]; then
        git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"
    else
        echo "pinned-citra-rev $rev" > "$lic_dir/SUBMODULES.txt"
    fi

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" --exclude="build-*" . | tar -xf - -C "$build"
    # CMake GenerateBuildInfo.cmake falls back to "UNKNOWN" without .git; provide GIT-COMMIT/GIT-TAG so Citra savestate revisions are stable 40-char SHAs.
    printf '%s\n' "$rev" > "$build/GIT-COMMIT"
    printf '%s\n' "${rev:0:9}" > "$build/GIT-TAG"

    if ! grep -q "RetroBox（headless 前端）" "$build/src/citra_libretro/vulkan/vk_swapchain.cpp"; then
        for pname in macos-vulkan queue validation savestate devicelost d16rg8 swshaders reload3ds resscale hwasync syncpresent; do
            local pfile="$script_dir/citra-libretro-$pname.patch"
            patch -d "$build" -p1 --forward --batch < "$pfile"
        done
    fi

    python3 - "$build/src/common/error.cpp" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
s = p.read_text()
old = "#if defined(__GLIBC__) && (_GNU_SOURCE || (_POSIX_C_SOURCE < 200112L && _XOPEN_SOURCE < 600))"
new = "#if (defined(__GLIBC__) || defined(__ANDROID__)) && (_GNU_SOURCE || (_POSIX_C_SOURCE < 200112L && _XOPEN_SOURCE < 600))"
if new not in s:
    assert old in s, "error.cpp strerror_r guard missing"
    p.write_text(s.replace(old, new, 1))
PY

    python3 - "$build/src/video_core/renderer_vulkan/vk_platform.cpp" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
s = p.read_text()
old = (
    "#ifdef ANDROID\n"
    "    // Android may override the Vulkan driver from the frontend.\n"
    "    if (auto library = context->GetDriverLibrary(); library) {\n"
    "        return library;\n"
    "    }\n"
    "#endif"
)
new = (
    "#ifdef ANDROID\n"
    "    // Android Libretro passes context=nullptr in headless Vulkan Instance ctor.\n"
    "    if (context) {\n"
    "        if (auto library = context->GetDriverLibrary(); library) {\n"
    "            return library;\n"
    "        }\n"
    "    }\n"
    "#endif"
)
if new not in s:
    assert old in s, "vk_platform.cpp OpenLibrary ANDROID anchor missing"
    s = s.replace(old, new, 1)
    p.write_text(s)
PY

    python3 - "$build/src/citra_libretro/CMakeLists.txt" <<'PY'
import pathlib, sys
p = pathlib.Path(sys.argv[1])
s = p.read_text()
extra = "\nif (ANDROID)\n    target_link_libraries(citra_libretro PRIVATE log)\nendif()\n"
if "target_link_libraries(citra_libretro PRIVATE log)" not in s:
    p.write_text(s + extra)
PY

    if [[ ! -f "$work/source-bundle.tgz" ]] || ! tar -tzf "$work/source-bundle.tgz" | grep -qxE '(\./)?GIT-COMMIT'; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" --exclude="build-*" .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    local glslang_bin
    glslang_bin=$(command -v glslang || command -v glslangValidator)
    local btype="Release"
    local cflags=""
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        btype="RelWithDebInfo"
        cflags="-g"
    fi
    cmake -G Ninja -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DCMAKE_BUILD_TYPE="$btype" \
        -DCMAKE_C_FLAGS="$cflags" \
        -DCMAKE_FIND_ROOT_PATH_MODE_PROGRAM=NEVER \
        -DGLSLANG="$glslang_bin" \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384" \
        -DENABLE_LIBRETRO=ON \
        -DENABLE_QT=OFF \
        -DENABLE_SDL2=OFF \
        -DENABLE_WEB_SERVICE=OFF \
        -DENABLE_SCRIPTING=OFF \
        -DENABLE_OPENAL=OFF \
        -DENABLE_LIBUSB=OFF \
        -DENABLE_CUBEB=OFF \
        -DENABLE_TESTS=OFF \
        -DENABLE_DEDICATED_ROOM=OFF \
        -DENABLE_LTO=OFF \
        -DENABLE_OPT=OFF \
        -DCITRA_WARNINGS_AS_ERRORS=OFF \
        -DCITRA_ENABLE_BUNDLE_TARGET=OFF \
        -DUSE_DISCORD_PRESENCE=OFF \
        >/dev/null
    cmake --build "$build/build-android" -j"$jobs" --target citra_libretro

    local dst="$out/arm64-v8a/libcitra_libretro.so"
    local so_path="$build/build-android/citra_libretro_android.so"
    if [[ ! -f "$so_path" ]]; then
        so_path="$build/build-android/citra_libretro.so"
    fi
    cp "$so_path" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi

    cp "$build/license.txt" "$lic_dir/license.txt"
    for pname in macos-vulkan queue validation savestate devicelost d16rg8 swshaders reload3ds resscale hwasync syncpresent; do
        cp "$script_dir/citra-libretro-$pname.patch" "$lic_dir/"
    done
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_pcsx2() {
    local rev="a28c11eaa79e4a25cc7d593d1af1c4c96d698007"
    local sha="a639133aec0b2dc2c16350dba877d788925f9a0fb1001ab69620e289651bb0d5"
    fetch_source "pcsx2" "libretro/parallel-ps2" "$rev" "$sha"
    local work="$root/target/android-tools/pcsx2-$rev"
    local lic_dir="$assets/licenses/pcsx2"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    local cmake_build_type="Release"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        cmake_build_type="RelWithDebInfo"
    fi
    cmake -G Ninja -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DCMAKE_BUILD_TYPE="$cmake_build_type" \
        -DLIBRETRO=ON \
        -DDISABLE_ADVANCE_SIMD=ON \
        -DUSE_VULKAN=ON \
        -DUSE_OPENGL=ON \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384"
    cmake --build "$build/build-android" -j"$jobs"
    local dst="$out/arm64-v8a/libpcsx2_libretro.so"
    cp "$build/build-android/bin/pcsx2_libretro.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi
    cp "$build/COPYING.GPLv3" "$lic_dir/COPYING.GPLv3"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source.tar.gz" "$lic_dir/source.tgz"
}

build_cemu() {
    local rev="2cd86b5072c58cdb467d88bf80273ad499ba0a5c"
    local work="$root/target/android-tools/cemu-$rev"
    local lic_dir="$assets/licenses/cemu"
    mkdir -p "$work" "$lic_dir"
    local cache="$work/src-cache"
    if [[ ! -f "$cache/src/libretro/CemuLibretro.cpp" || ! -f "$cache/dependencies/Vulkan-Headers/CMakeLists.txt" ]]; then
        rm -rf "$cache"
        git clone --no-checkout https://github.com/libretro/parallel-gx2.git "$cache"
        git -C "$cache" fetch --depth=1 origin "$rev"
        git -C "$cache" checkout --force "$rev"
        git -C "$cache" submodule update --init --recursive --depth=1
    fi
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" . | tar -xf - -C "$build"
    for p in 04-addon-titles 06-runtime-mods 07-shader-warmup 08-android-perf; do
        patch -d "$build" -p1 < "$script_dir/cemu-libretro-$p.patch"
    done
    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" \
            --exclude="obj" \
            --exclude="dependencies/metal-cpp" \
            --exclude="test" \
            --exclude=".github" \
            .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi
    local cemu_dbg="-O3"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        cemu_dbg="-O2 -g"
    fi
    local ndk_prebuilt
    ndk_prebuilt=$(dirname "$llvm_bin")
    make -C "$build" -j"$jobs" \
        platform=android-arm64 \
        ANDROID_API=26 \
        NO_SUBMODULE_FETCH=1 \
        ANDROID_NDK_LLVM="$ndk_prebuilt" \
        DEBUG=0 \
        EXTRA_FLAGS="$cemu_dbg" \
        LDFLAGS="-fPIC -shared -Wl,--no-undefined -Wl,--version-script=src/libretro/link.T -Wl,-z,noexecstack -static-libstdc++ -Wl,-z,max-page-size=16384"
    local dst="$out/arm64-v8a/libcemu_libretro.so"
    cp "$build/parallel_gx2_libretro_android.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi
    cp "$build/LICENSE.txt" "$lic_dir/LICENSE.txt"
    for p in 04-addon-titles 06-runtime-mods 07-shader-warmup 08-android-perf; do
        cp "$script_dir/cemu-libretro-$p.patch" "$lic_dir/"
    done
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_vita3k() {
    local rev="ce7eba3f2e15b0d300730075f2b0acb16af9495f"
    local work="$root/target/android-tools/vita3k-$rev"
    local lic_dir="$assets/licenses/vita3k"
    mkdir -p "$work/deps" "$lic_dir"
    local cache="$work/src-cache"
    if [[ ! -f "$cache/CMakeLists.txt" || ! -f "$cache/external/boost/boost/version.hpp" ]]; then
        rm -rf "$cache"
        git clone --no-checkout -b libretro https://github.com/WizzardSK/vita3k-libretro.git "$cache"
        git -C "$cache" fetch --depth=1 origin "$rev"
        git -C "$cache" checkout --force "$rev"
        git -C "$cache" submodule update --init --recursive --depth=1
    fi
    git -C "$cache" submodule status > "$lic_dir/SUBMODULES.txt"

    local ssl_ver="3.6.1"
    local ssl_sha="b1bfedcd5b289ff22aee87c9d600f515767ebf45f77168cb6d64f231f518a82e"
    local ssl_tgz="$work/deps/openssl-$ssl_ver.tar.gz"
    if [[ ! -f "$ssl_tgz" ]]; then
        curl -fsSL --retry 3 "https://github.com/openssl/openssl/releases/download/openssl-$ssl_ver/openssl-$ssl_ver.tar.gz" -o "$ssl_tgz.part"
        echo "$ssl_sha  $ssl_tgz.part" | shasum -a 256 -c -
        mv "$ssl_tgz.part" "$ssl_tgz"
    fi
    echo "$ssl_sha  $ssl_tgz" | shasum -a 256 -c -

    local ssl_out="$work/openssl-out"
    if [[ ! -f "$ssl_out/lib/libssl.a" || ! -f "$ssl_out/lib/libcrypto.a" ]]; then
        local ssl_build
        ssl_build=$(mktemp -d "$work/ssl.XXXXXX")
        tar -xzf "$ssl_tgz" --strip-components 1 -C "$ssl_build"
        (
            cd "$ssl_build"
            export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
            export PATH="$llvm_bin:$PATH"
            ./Configure android-arm64 -D__ANDROID_API__=26 no-shared no-tests --prefix="$ssl_out" --libdir=lib
            make -j"$jobs" build_libs
            make install_dev
        )
        rm -rf "$ssl_build"
    fi

    local curl_rev="68720b4837284335b2d63cb358f8f6ce65f5bc55"
    local curl_sha="93cce13a8f65bf83e27a277916fb69917736fb578a8e6c24630175d506f9d4e5"
    local curl_tgz="$work/deps/curl-$curl_rev.tar.gz"
    local curl_src="$work/curl-src"
    if [[ ! -f "$curl_tgz" ]]; then
        curl -fsSL --retry 3 "https://codeload.github.com/curl/curl/tar.gz/$curl_rev" -o "$curl_tgz.part"
        echo "$curl_sha  $curl_tgz.part" | shasum -a 256 -c -
        mv "$curl_tgz.part" "$curl_tgz"
    fi
    echo "$curl_sha  $curl_tgz" | shasum -a 256 -c -
    if [[ ! -f "$curl_src/CMakeLists.txt" ]]; then
        rm -rf "$curl_src"
        mkdir -p "$curl_src"
        tar -xzf "$curl_tgz" --strip-components 1 -C "$curl_src"
    fi

    local ff_sha="c4dfabaf8e216fddae946edfd970e9e28f4be34c4ba14ad60e42b1570c11b218"
    local ff_zip="$work/deps/ffmpeg-android-arm64.zip"
    if [[ ! -f "$ff_zip" ]]; then
        curl -fsSL --retry 3 "https://github.com/Vita3K/ffmpeg-core/releases/download/eaf918c/ffmpeg-android-arm64.zip" -o "$ff_zip.part"
        echo "$ff_sha  $ff_zip.part" | shasum -a 256 -c -
        mv "$ff_zip.part" "$ff_zip"
    fi
    echo "$ff_sha  $ff_zip" | shasum -a 256 -c -

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -cf - -C "$cache" --exclude=".git" . | tar -xf - -C "$build"
    patch -d "$build" -p1 < "$script_dir/vita3k-libretro-android.patch"
    if [[ ! -f "$work/source-bundle.tgz" ]]; then
        local bundle_tmp="$work/source-bundle.tmp.$$"
        tar -czf "$bundle_tmp" -C "$build" \
            --exclude="build-android" \
            --exclude="external/boost/doc" \
            --exclude="external/boost/libs/*/test" \
            .
        mv "$bundle_tmp" "$work/source-bundle.tgz"
    fi

    local zlib_out="$build/zlib-out"
    mkdir -p "$zlib_out/obj"
    local z_cc="$llvm_bin/aarch64-linux-android26-clang"
    for zc in adler32.c compress.c crc32.c deflate.c gzclose.c gzlib.c gzread.c gzwrite.c infback.c inffast.c inflate.c inftrees.c trees.c uncompr.c zutil.c; do
        "$z_cc" -O3 -fPIC -DZ_HAVE_UNISTD_H -c "$build/external/psvpfstools/zlib/$zc" -o "$zlib_out/obj/${zc%.c}.o"
    done
    "$llvm_bin/llvm-ar" rcs "$zlib_out/libz.a" "$zlib_out/obj"/*.o

    local cmake_build_type="Release"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        cmake_build_type="RelWithDebInfo"
    fi
    local py_bin
    py_bin=$(command -v python3.12 || command -v python3)
    cmake -G Ninja -S "$build" -B "$build/build-android" \
        -DCMAKE_TOOLCHAIN_FILE="$toolchain_cmake" \
        -DANDROID_ABI=arm64-v8a \
        -DANDROID_PLATFORM=android-26 \
        -DANDROID_STL=c++_static \
        -DANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON \
        -DCMAKE_BUILD_TYPE="$cmake_build_type" \
        -DUSE_VITA3K_UPDATE=OFF \
        -DVITA3K_FORCE_CUSTOM_BOOST=ON \
        -DVITA3K_FORCE_SYSTEM_BOOST=OFF \
        -DBoost_INCLUDE_DIR="$build/external/boost" \
        -DOPENSSL_ROOT_DIR="$ssl_out" \
        -DOPENSSL_INCLUDE_DIR="$ssl_out/include" \
        -DOPENSSL_SSL_LIBRARY="$ssl_out/lib/libssl.a" \
        -DOPENSSL_CRYPTO_LIBRARY="$ssl_out/lib/libcrypto.a" \
        -DZLIB_INCLUDE_DIR="$build/external/psvpfstools/zlib" \
        -DZLIB_LIBRARY="$zlib_out/libz.a" \
        -DFFMPEG_GIT_SHA=eaf918c \
        -DSDL_SYSTEM_ICONV=OFF \
        -DPython3_EXECUTABLE="$py_bin" \
        -DFETCHCONTENT_SOURCE_DIR_CURL="$curl_src" \
        -DCMAKE_SHARED_LINKER_FLAGS="-Wl,-z,max-page-size=16384"
    mkdir -p "$build/build-android/external"
    cp "$ff_zip" "$build/build-android/external/ffmpeg.zip"
    cmake --build "$build/build-android" -j"$jobs" --target vita3k_libretro
    local dst="$out/arm64-v8a/libvita3k_libretro.so"
    cp "$build/build-android/lib/vita3k_libretro.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi
    cp "$build/COPYING.txt" "$lic_dir/COPYING.txt"
    cp "$script_dir/vita3k-libretro-android.patch" "$lic_dir/"
    cp "$script_dir/build-cores-android.sh" "$lic_dir/"
    cp "$work/source-bundle.tgz" "$lic_dir/source.tgz"
}

build_ruffle() {
    local rev="e7a2498f8791ad286e3772cf199814b1722bb75f"
    local sha="a2e9329a978067b4ed5fe06f79880b41555b787a2ace89cd03ac1be8e57f3bdc"
    fetch_source "ruffle" "JesseTG/ruffle_libretro" "$rev" "$sha"
    local work="$root/target/android-tools/ruffle-$rev"
    local lic_dir="$assets/licenses/ruffle"
    mkdir -p "$lic_dir"
    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN

    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    patch -d "$build" -p1 < "$script_dir/ruffle-libretro-wgpu-core-vulkan.patch"
    patch -d "$build" -p1 < "$script_dir/ruffle-libretro-navigator.patch"
    patch -d "$build" -p1 < "$script_dir/ruffle-libretro-audio.patch"
    patch -d "$build" -p1 < "$script_dir/ruffle-libretro-android.patch"
    printf '\n[workspace]\n' >> "$build/Cargo.toml"

    local ndk_prebuilt
    ndk_prebuilt=$(dirname "$llvm_bin")
    local ndk_sysroot="$ndk_prebuilt/sysroot"
    (
        cd "$build"
        env -u RUSTFLAGS \
            LIBCLANG_PATH="$ndk_prebuilt/lib" \
            CC_aarch64_linux_android="$llvm_bin/aarch64-linux-android26-clang" \
            CXX_aarch64_linux_android="$llvm_bin/aarch64-linux-android26-clang++" \
            AR_aarch64_linux_android="$llvm_bin/llvm-ar" \
            CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$llvm_bin/aarch64-linux-android26-clang" \
            CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-landroid" \
            BINDGEN_EXTRA_CLANG_ARGS_aarch64_linux_android="--target=aarch64-linux-android26 -D__ANDROID_MIN_SDK_VERSION__=26 -I$ndk_sysroot/usr/include -I$ndk_sysroot/usr/include/aarch64-linux-android" \
            CARGO_TARGET_DIR="$work/cargo-target" \
            cargo build --release --target aarch64-linux-android
    )
    local dst="$out/arm64-v8a/libruffle_libretro.so"
    cp "$work/cargo-target/aarch64-linux-android/release/libruffle_libretro.so" "$dst"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi
    printf "ruffle_libretro license: MIT OR Apache-2.0 (see Cargo.toml)\n" > "$lic_dir/LICENSE.txt"
    cp "$script_dir/ruffle-libretro-wgpu-core-vulkan.patch" \
        "$script_dir/ruffle-libretro-navigator.patch" \
        "$script_dir/ruffle-libretro-audio.patch" \
        "$script_dir/ruffle-libretro-android.patch" \
        "$script_dir/build-cores-android.sh" \
        "$lic_dir/"
    cp "$work/source.tar.gz" "$lic_dir/source.tgz"
}

build_freej2me() {
    local rev="eb4ac87e9a0b212ba701691eb67ee4892b2b1173"
    local sha="a94aa6ea0cf86dc5165e54489e5c2406b5a4ee8d8defa41749c2d1b30842f06c"
    fetch_source "freej2me" "hex007/freej2me" "$rev" "$sha"
    local work="$root/target/android-tools/freej2me-$rev"
    local lic_dir="$assets/licenses/freej2me"
    mkdir -p "$lic_dir" "$assets/freej2me"

    local dx_sha="b29c1c21e52ed6238cd3fed39d880a17ecf2360118604548cea8821be6801e1c"
    local dx_jar="$root/target/android-tools/dalvik-dx-9.0.0_r3.jar"
    if [[ ! -f "$dx_jar" ]]; then
        curl -fsSL --retry 3 "https://repo1.maven.org/maven2/com/jakewharton/android/repackaged/dalvik-dx/9.0.0_r3/dalvik-dx-9.0.0_r3.jar" -o "$dx_jar.part"
        echo "$dx_sha  $dx_jar.part" | shasum -a 256 -c -
        mv "$dx_jar.part" "$dx_jar"
    fi
    echo "$dx_sha  $dx_jar" | shasum -a 256 -c -

    local build
    build=$(mktemp -d "$work/build.XXXXXX")
    trap 'rm -rf "$build"' RETURN
    tar -xzf "$work/source.tar.gz" --strip-components 1 -C "$build"
    patch -d "$build" -p1 < "$script_dir/freej2me-jdk9-compat.patch"
    patch -d "$build" -p1 < "$script_dir/freej2me-android.patch"

    local dbg_flag="-O3"
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} == 1 ]]; then
        dbg_flag="-O2 -g"
    fi
    local dst="$out/arm64-v8a/libfreej2me_libretro.so"
    (
        cd "$build/src/libretro"
        # shellcheck disable=SC2086
        "$llvm_bin/aarch64-linux-android26-clang" $dbg_flag -fPIC -shared \
            -Wall -Wno-unused-parameter -D__LIBRETRO__ -I. -Ideps/libretro-common/include \
            -Wl,-z,noexecstack -Wl,--version-script=link.T -Wl,--no-undefined -Wl,-z,max-page-size=16384 \
            freej2me_libretro.c bundled_jre.c \
            deps/libretro-common/file/file_path.c \
            deps/libretro-common/compat/compat_strl.c \
            deps/libretro-common/compat/compat_strcasestr.c \
            -lm -ldl -o "$dst"
    )
    if [[ ${RETROBOX_ANDROID_UNSTRIPPED_CORE:-0} != 1 ]]; then
        "$llvm_bin/llvm-strip" --strip-unneeded "$dst"
    fi

    local sdk_root="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}"
    local android_jar
    android_jar=$(ls -1d "$sdk_root"/platforms/android-*/android.jar 2>/dev/null | sort -V | tail -n 1 || true)
    local d8_jar
    d8_jar=$(ls -1d "$sdk_root"/build-tools/*/lib/d8.jar 2>/dev/null | sort -V | tail -n 1 || true)
    [[ -f "$android_jar" && -f "$d8_jar" ]] || {
        echo "Missing Android SDK android.jar or d8.jar under $sdk_root" >&2
        exit 1
    }
    rm -f "$build/src/org/recompile/freej2me/FreeJ2ME.java" "$build/src/org/recompile/freej2me/Anbu.java"
    rm -rf "$build/src/org/objectweb/asm/xml" "$build/j2me-classes" "$build/j2me-dex"
    mkdir -p "$build/j2me-classes" "$build/j2me-dex"
    find "$build/src" -name "*.java" > "$build/j2me-sources.txt"
    javac -Xlint:-options -source 8 -target 8 -encoding UTF-8 \
        -bootclasspath "$android_jar" -cp "$dx_jar" \
        -d "$build/j2me-classes" @"$build/j2me-sources.txt"
    jar cf "$build/freej2me-android.jar" -C "$build/j2me-classes" .
    java -cp "$d8_jar" com.android.tools.r8.D8 \
        --min-api 26 --lib "$android_jar" --output "$build/j2me-dex" \
        "$build/freej2me-android.jar" "$dx_jar"
    cp -f "$build/j2me-dex/classes.dex" "$assets/freej2me/freej2me-android.dex"

    cp "$build/LICENSE" "$lic_dir/LICENSE"
    cp "$script_dir/freej2me-jdk9-compat.patch" \
        "$script_dir/freej2me-android.patch" \
        "$script_dir/build-cores-android.sh" \
        "$lic_dir/"
    cp "$work/source.tar.gz" "$lic_dir/source.tgz"
}

for core in "${want[@]}"; do
    echo "[build-cores-android] Building $core (arm64-v8a)..."
    case "$core" in
        fceumm)
            bash "$script_dir/build-fceumm-android.sh" "$out" "$assets"
            ;;
        gambatte)
            build_gambatte
            ;;
        mgba)
            build_mgba
            ;;
        mednafen_pce)
            build_ndk_make_core "mednafen_pce" "libretro/beetle-pce-libretro" \
                "5cafa6cdf071e5017e2399efb093b21ee1bb90a2" \
                "041635cd51085deceb3e7273786c4976cd87eb1002caf14a9d6907b8d41660e5" \
                "COPYING" ""
            ;;
        stella2014)
            build_ndk_make_core "stella2014" "libretro/stella2014-libretro" \
                "7d1361e407e63f29e52892655069e5fb4096e691" \
                "c0f5e53f3c21e7760e434784634d44a02e57a30917da5279cfd3add4736afd82" \
                "stella/license.txt" ""
            ;;
        mednafen_wswan)
            build_ndk_make_core "mednafen_wswan" "libretro/beetle-wswan-libretro" \
                "77d26500ac23f7d30ecfd4014a9ce2bdcbe67963" \
                "7f20c166817acabcec5ad682ced4a567fa9de536027f18c3da520a79c19a4149" \
                "COPYING" ""
            ;;
        mednafen_ngp)
            build_ndk_make_core "mednafen_ngp" "libretro/beetle-ngp-libretro" \
                "a50d5ac288a81f2104ddf43195a4efdd15c72227" \
                "ffeabf2a357548f3a55423d542c31bb1e08571d81d7104f8213df3bfa2eb9c9f" \
                "COPYING" ""
            ;;
        mupen64plus_next)
            build_mupen64plus_next
            ;;
        ppsspp)
            build_ppsspp
            ;;
        pcsx_rearmed)
            build_pcsx_rearmed
            ;;
        melonds)
            build_melonds
            ;;
        snes9x)
            build_ndk_make_core "snes9x" "libretro/snes9x" \
                "af870e0e46e02c64818d02db221040cc06d4aafc" \
                "fb00fd185361db48c699550730ec6cd0523e068fdd017632b9d5c951719b4448" \
                "LICENSE filter/snes_ntsc-license.txt" "" "libretro"
            ;;
        genesis_plus_gx)
            build_ndk_make_core "genesis_plus_gx" "libretro/Genesis-Plus-GX" \
                "5d0164bc3f6795c84bc1f0035554743d14604acc" \
                "d8999bce1aee68488f95e02e21b2000406cc91611768c93c84a4aa9925e78b90" \
                "LICENSE.txt" "" "libretro"
            ;;
        fbneo)
            build_fbneo
            ;;
        picodrive)
            build_picodrive
            ;;
        mednafen_saturn)
            build_ndk_make_core "mednafen_saturn" "libretro/beetle-saturn-libretro" \
                "863e8760cc0a5017419b693821b18b1279f52272" \
                "bd46716265c6311fde598f0668224fa4774a4b4649066237981f54dd328d93d5" \
                "COPYING" ""
            ;;
        mednafen_pcfx)
            build_ndk_make_core "mednafen_pcfx" "libretro/beetle-pcfx-libretro" \
                "c1650bad5fbdcc3c3ccd45e29e3983e1ccf16cff" \
                "479b00626f98bf94b60b1041cbfe622b7eb80af280e642fa73ae1a5dfab018d1" \
                "COPYING" ""
            ;;
        mame2003_plus)
            build_ndk_make_core "mame2003_plus" "libretro/mame2003-plus-libretro" \
                "d8f78d701e03bb2b9bf04d19557afe12ac916a3e" \
                "a9e1986043efa24fef6c670f3c3a0d4202c2ab3cd6ef454cf55541e4523a6568" \
                "LICENSE.md" ""
            ;;
        flycast)
            build_flycast
            ;;
        dolphin)
            build_dolphin
            ;;
        citra)
            build_citra
            ;;
        pcsx2)
            build_pcsx2
            ;;
        cemu)
            build_cemu
            ;;
        vita3k)
            build_vita3k
            ;;
        ruffle)
            build_ruffle
            ;;
        freej2me)
            build_freej2me
            ;;
        *)
            echo "Unknown Android core: $core" >&2
            exit 1
            ;;
    esac
done
echo "[build-cores-android] Completed: ${want[*]}"
