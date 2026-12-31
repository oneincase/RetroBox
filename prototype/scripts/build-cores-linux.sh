#!/usr/bin/env bash
set -euo pipefail

# 构建或拉取 Linux x86_64 全 26 枚 Libretro 核心（覆盖 28 平台）至 platforms/linux/，
# 并构建 jlink 精简 JRE（platforms/linux/jre）与 FreeJ2ME jar、审计 .so 运行库依赖。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$WORKSPACE/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/build-cores-linux.sh" ]]; then
    exec bash "$_core_repo/scripts/build-cores-linux.sh" "$@"
  fi
fi
SRC_ROOT="$WORKSPACE/cores-src"
OUT_DIR="$WORKSPACE/platforms/linux-x86_64"
JRE_OUT="$OUT_DIR/jre"

FILTER="${1:-all}"
FETCH_BUILDBOT="${FETCH_BUILDBOT:-0}"
BUILD_CITRA_VULKAN="${BUILD_CITRA_VULKAN:-0}"
BUILD_VITA3K="${BUILD_VITA3K:-0}"
BUILD_CEMU="${BUILD_CEMU:-0}"
MAX_GLIBC="${MAX_GLIBC:-2.35}"
SKIP_JRE="${SKIP_JRE:-0}"
CLEAN_CORE_BUILD_DIRS="${CLEAN_CORE_BUILD_DIRS:-0}"
VITA3K_USE_LTO="${VITA3K_USE_LTO:-0}"
JOBS="${JOBS:-$(nproc 2>/dev/null || echo 4)}"
VITA3K_JOBS="${VITA3K_JOBS:-$JOBS}"

FBNEO_REV="${FBNEO_REV:-a559778bdc4566fe6fa6c27947a320200faf7778}"
RUFFLE_REV="${RUFFLE_REV:-e7a2498f8791ad286e3772cf199814b1722bb75f}"
FREEJ2ME_REV="${FREEJ2ME_REV:-eb4ac87e9a0b212ba701691eb67ee4892b2b1173}"
VITA3K_REV="${VITA3K_REV:-ce7eba3f2e15b0d300730075f2b0acb16af9495f}"
CEMU_REV="${CEMU_REV:-4276022ee50d1164c0c224b99d7dc9b1bca268cd}"
PPSSPP_REV="${PPSSPP_REV:-7b4ddb426bbe9e287bb7f19b0cfaebb4ea0d41d8}"

mkdir -p "$SRC_ROOT" "$OUT_DIR"

retry_cmd() {
  local attempt=1
  local max_attempts=4
  while true; do
    if "$@"; then
      return 0
    fi
    if [[ "$attempt" -ge "$max_attempts" ]]; then
      echo "ERROR: command failed after $max_attempts attempts: $*" >&2
      return 1
    fi
    echo "WARN: command failed (attempt $attempt/$max_attempts), retrying in $((attempt * 5))s..." >&2
    sleep $((attempt * 5))
    attempt=$((attempt + 1))
  done
}

clone_pinned_repo() {
  local url="$1"
  local dir="$2"
  local rev="$3"
  shift 3
  local with_submodules=0
  local clone_args=()
  for arg in "$@"; do
    if [[ "$arg" == "--recursive" ]]; then
      with_submodules=1
    else
      clone_args+=("$arg")
    fi
  done
  if [[ ! -d "$dir/.git" ]]; then
    rm -rf "$dir"
    retry_cmd git clone --no-checkout ${clone_args[@]+"${clone_args[@]}"} "$url" "$dir"
  fi
  (
    cd "$dir"
    retry_cmd git fetch --depth 1 origin "$rev"
    git checkout -qf "$rev"
    if [[ "$with_submodules" == "1" ]]; then
      git submodule sync --recursive
      retry_cmd git submodule update --init --recursive --depth=1 \
        || retry_cmd git submodule update --init --recursive
    fi
  )
}

# 校验 FreeJ2ME patch 含 __APPLE__ 守卫
if [[ -f "$SCRIPT_DIR/freej2me-hide-dock.patch" ]] && ! grep -q "#ifdef __APPLE__" "$SCRIPT_DIR/freej2me-hide-dock.patch"; then
  echo "ERROR: freej2me-hide-dock.patch must guard UIElement with #ifdef __APPLE__" >&2
  exit 1
fi

BUILDBOT_CORES=(
  melonds_libretro.so
  gambatte_libretro.so
  mgba_libretro.so
  snes9x_libretro.so
  genesis_plus_gx_libretro.so
  mednafen_pce_libretro.so
  mame2003_plus_libretro.so
  pcsx_rearmed_libretro.so
  ppsspp_libretro.so
  citra_libretro.so
  mednafen_wswan_libretro.so
  mednafen_ngp_libretro.so
  mednafen_pcfx_libretro.so
  mednafen_saturn_libretro.so
  stella2014_libretro.so
  mupen64plus_next_libretro.so
  parallel_dc_libretro.so
  picodrive_libretro.so
  dolphin_libretro.so
  pcsx2_libretro.so
)

if [[ "$FILTER" == all || "$FILTER" == fceumm || "$FILTER" == fceumm_libretro.so ]]; then
  bash "$SCRIPT_DIR/build-fceumm.sh" linux "$OUT_DIR" "$OUT_DIR/licenses"
  [[ "$FILTER" == all ]] || exit 0
fi

if [[ "$FETCH_BUILDBOT" == "1" ]]; then
  echo "[cores-linux] Verifying pinned x86_64 cores from Libretro buildbot -> $OUT_DIR"
  for so in "${BUILDBOT_CORES[@]}"; do
    [[ "$FILTER" != "all" && "$so" != *"$FILTER"* ]] && continue
    [[ "$so" == "citra_libretro.so" && "$BUILD_CITRA_VULKAN" == "1" ]] && continue
    python3 "$SCRIPT_DIR/core_inputs.py" "$so" "$OUT_DIR"
    echo "  + $so"
  done
fi

if [[ "$BUILD_CITRA_VULKAN" == "1" && ( "$FILTER" == "all" || "$FILTER" == "citra" ) ]]; then
  citra_dir="$SRC_ROOT/citra-libretro"
  clone_pinned_repo https://github.com/libretro/citra.git "$citra_dir" ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3 --recursive --depth=1
  (
    cd "$citra_dir"
    if ! git apply --reverse --check "$SCRIPT_DIR/citra-libretro-syncpresent.patch" >/dev/null 2>&1; then
      for name in macos-vulkan queue validation savestate devicelost d16rg8 swshaders reload3ds resscale hwasync syncpresent; do
        patch="$SCRIPT_DIR/citra-libretro-$name.patch"
        if ! git apply --reverse --check "$patch" >/dev/null 2>&1; then
          git apply "$patch"
        fi
      done
    fi
    cmake -G Ninja -S . -B build-linux \
      -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_BUILD_TYPE=Release \
      -DENABLE_LIBRETRO=ON -DENABLE_QT=OFF -DENABLE_SDL2=OFF -DENABLE_WEB_SERVICE=OFF \
      -DENABLE_SCRIPTING=OFF -DENABLE_OPENAL=OFF -DENABLE_LIBUSB=OFF -DENABLE_CUBEB=OFF \
      -DENABLE_TESTS=OFF -DENABLE_OPT=OFF
    ninja -C build-linux -j"$JOBS" citra_libretro
    cp -f build-linux/citra_libretro.so "$OUT_DIR/citra_libretro.so"
  )
  [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]] && rm -rf "$citra_dir/build-linux"
fi

apply_patch_safe() {
  local repo="$1"
  local patch="$2"
  [[ -f "$patch" ]] || return 0
  if git -C "$repo" apply --reverse --check "$patch" >/dev/null 2>&1; then
    return 0
  fi
  git -C "$repo" apply "$patch"
}

if [[ "$FILTER" == "all" || "$FILTER" == "fbneo" ]]; then
  fbneo_dir="$SRC_ROOT/FBNeo"
  clone_pinned_repo https://github.com/libretro/FBNeo.git "$fbneo_dir" "$FBNEO_REV" --depth=1
  apply_patch_safe "$fbneo_dir" "$SCRIPT_DIR/fbneo-neomahjong-dip-offset.patch"
  make -C "$fbneo_dir/src/burner/libretro" -j"$JOBS"
  cp -f "$fbneo_dir/src/burner/libretro/fbneo_libretro.so" "$OUT_DIR/"
  [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]] && rm -rf "$fbneo_dir/src/burner/libretro/obj" "$fbneo_dir/obj"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "ruffle" ]]; then
  ruffle_dir="$SRC_ROOT/ruffle_libretro"
  clone_pinned_repo https://github.com/JesseTG/ruffle_libretro.git "$ruffle_dir" "$RUFFLE_REV" --recursive --depth=1
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-wgpu-core-vulkan.patch"
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-navigator.patch"
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-audio.patch"
  if ! (cd "$ruffle_dir" && env -u RUSTFLAGS OPENSSL_STATIC=1 cargo build --release -p ruffle_libretro); then
    echo "WARN: static OpenSSL ruffle build failed; retrying with system shared OpenSSL" >&2
    (cd "$ruffle_dir" && env -u RUSTFLAGS cargo build --release -p ruffle_libretro)
  fi
  cp -f "$ruffle_dir/target/release/libruffle_libretro.so" "$OUT_DIR/ruffle_libretro.so"
  [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]] && rm -rf "$ruffle_dir/target"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "freej2me" ]]; then
  j2me_dir="$SRC_ROOT/freej2me"
  clone_pinned_repo https://github.com/hex007/freej2me.git "$j2me_dir" "$FREEJ2ME_REV" --depth=1
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-jdk9-compat.patch"
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-hide-dock.patch"
  make -C "$j2me_dir/src/libretro" CC="gcc -std=gnu17" -j"$JOBS"
  cp -f "$j2me_dir/src/libretro/freej2me_libretro.so" "$OUT_DIR/"
  if command -v ant >/dev/null 2>&1; then
    (cd "$j2me_dir" && ant)
    if [[ -f "$j2me_dir/build/freej2me-lr.jar" ]]; then
      cp -f "$j2me_dir/build/freej2me-lr.jar" "$OUT_DIR/freej2me-lr.jar"
    fi
  else
    echo "WARNING: ant not found; skipped freej2me-lr.jar build." >&2
  fi
  [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]] && rm -rf "$j2me_dir/build" "$j2me_dir/src/libretro/"*.o
fi

if [[ "$FILTER" == "vita3k" || ( "$BUILD_VITA3K" == "1" && "$FILTER" == "all" ) ]]; then
  vita3k_dir="$SRC_ROOT/vita3k-libretro"
  clone_pinned_repo https://github.com/WizzardSK/vita3k-libretro.git "$vita3k_dir" "$VITA3K_REV" --recursive --depth=1 -b libretro
  (
    cd "$vita3k_dir"
    apply_patch_safe "$vita3k_dir" "$SCRIPT_DIR/vita3k-libretro-ranges-contains.patch"
    cc="${CC:-$(command -v clang-20 || command -v clang || true)}"
    cxx="${CXX:-$(command -v clang++-20 || command -v clang++ || true)}"
    [[ -n "$cc" && -n "$cxx" ]] || { echo "ERROR: Vita3K requires clang-20/clang++-20 (C++23)" >&2; exit 1; }
    if ! printf '#include <expected>\nstd::expected<int, int> ok() { return 1; }\n' | "$cxx" -std=c++23 -x c++ -fsyntax-only - >/dev/null 2>&1; then
      echo "ERROR: $cxx -std=c++23 cannot compile <expected>; install libstdc++-12-dev / g++-12 or newer." >&2
      exit 1
    fi
    linker_flags="-Wl,-Bsymbolic"
    if command -v ld.lld-20 >/dev/null 2>&1; then
      linker_flags="-fuse-ld=lld-20 -Wl,-Bsymbolic"
    fi
    lto_args=()
    if [[ "$VITA3K_USE_LTO" != "1" ]]; then
      lto_args=(-DUSE_LTO=NEVER)
    fi
    python_bin="$(command -v python3.12 || command -v python3 || true)"
    if [[ -z "$python_bin" ]] || ! "$python_bin" -c 'import sys; sys.exit(sys.version_info < (3, 12))'; then
      echo "ERROR: Vita3K language catalog generation requires Python 3.12+" >&2
      exit 1
    fi
    retry_cmd cmake --preset linux-ninja-clang -DPython3_EXECUTABLE="$python_bin" -DBUILD_LIBRETRO=ON \
      -DCMAKE_C_COMPILER="$cc" -DCMAKE_CXX_COMPILER="$cxx" \
      -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_LINKER_TYPE=LLD \
      -DCMAKE_SHARED_LINKER_FLAGS="$linker_flags" -DVITA3K_FORCE_CUSTOM_BOOST=ON \
      ${lto_args[@]+"${lto_args[@]}"}
    cmake --build build/linux-ninja-clang --config Release --target vita3k_libretro -j"$VITA3K_JOBS"
    built="$(find build/linux-ninja-clang -name 'vita3k_libretro.so' | grep -i release | head -n 1 || true)"
    [[ -n "$built" ]] || built="$(find build/linux-ninja-clang -name 'vita3k_libretro.so' | head -n 1 || true)"
    [[ -n "$built" ]] || { echo "ERROR: vita3k_libretro.so missing after build" >&2; exit 1; }
    strip --strip-unneeded "$built" || true
    cp -f "$built" "$OUT_DIR/vita3k_libretro.so"
    echo "  + vita3k_libretro.so"
  )
  [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]] && rm -rf "$vita3k_dir/build"
fi

if [[ "$FILTER" == "cemu" || ( "$BUILD_CEMU" == "1" && "$FILTER" == "all" ) ]]; then
  cemu_dir="$SRC_ROOT/parallel-gx2"
  clone_pinned_repo https://github.com/libretro/parallel-gx2.git "$cemu_dir" "$CEMU_REV" --recursive --depth=1 -b libretro
  (
    cd "$cemu_dir"
    apply_patch_safe "$cemu_dir" "$SCRIPT_DIR/cemu-libretro-04-addon-titles.patch"
    apply_patch_safe "$cemu_dir" "$SCRIPT_DIR/cemu-libretro-06-runtime-mods.patch"
    apply_patch_safe "$cemu_dir" "$SCRIPT_DIR/cemu-libretro-07-shader-warmup.patch"
    cc="${CC:-$(command -v gcc-12 || command -v gcc || true)}"
    cxx="${CXX:-$(command -v g++-12 || command -v g++ || true)}"
    make -j"$JOBS" CC="$cc" CXX="$cxx"
    built="$(find . -maxdepth 2 -name 'parallel_gx2_libretro.so' -o -name 'cemu_libretro.so' | head -n 1 || true)"
    [[ -n "$built" ]] || { echo "ERROR: parallel_gx2_libretro.so missing after build" >&2; exit 1; }
    strip --strip-unneeded "$built" || true
    cp -f "$built" "$OUT_DIR/cemu_libretro.so"
    echo "  + cemu_libretro.so"
  )
  [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]] && rm -rf "$cemu_dir/obj"
fi

if [[ ! -d "$OUT_DIR/PPSSPP/assets" ]]; then
  ppsspp_dir="$SRC_ROOT/ppsspp-assets"
  clone_pinned_repo https://github.com/libretro/ppsspp.git "$ppsspp_dir" "$PPSSPP_REV" --depth=1 --filter=blob:none --sparse
  git -C "$ppsspp_dir" sparse-checkout set assets
  mkdir -p "$OUT_DIR/PPSSPP"
  cp -R "$ppsspp_dir/assets" "$OUT_DIR/PPSSPP/assets"
fi

if [[ "$SKIP_JRE" != "1" ]] && command -v jlink >/dev/null 2>&1; then
  echo "[cores-linux] Building trimmed JRE with jlink -> $JRE_OUT"
  rm -rf "$JRE_OUT"
  jlink \
    --add-modules java.base,java.desktop,java.logging,java.naming \
    --strip-debug --no-man-pages --no-header-files --compress=zip-6 \
    --output "$JRE_OUT"
fi

if [[ "$FILTER" == "all" ]]; then
  expected_list=("${BUILDBOT_CORES[@]}" fceumm_libretro.so fbneo_libretro.so ruffle_libretro.so freej2me_libretro.so)
  [[ "$BUILD_VITA3K" == "1" ]] && expected_list+=(vita3k_libretro.so)
  [[ "$BUILD_CEMU" == "1" ]] && expected_list+=(cemu_libretro.so)
  missing=0
  for expected in "${expected_list[@]}"; do
    if [[ ! -f "$OUT_DIR/$expected" ]]; then
      echo "ERROR: missing expected Linux core: $OUT_DIR/$expected" >&2
      missing=$((missing + 1))
    fi
  done
  [[ "$missing" -eq 0 ]] || exit 1
  echo "[cores-linux] Verified ${#expected_list[@]} Linux core(s) under $OUT_DIR"
fi

# 归档开源许可证与核心构建溯源清单（LEGAL-001）
LIC_OUT="$OUT_DIR/licenses"
# Keep the verified FCEUmm source bundle across partial builds.
if [[ -d "$LIC_OUT" ]]; then
  find "$LIC_OUT" -mindepth 1 -maxdepth 1 ! -name fceumm -exec rm -r {} +
fi
mkdir -p "$LIC_OUT"
[[ -f "$WORKSPACE/LICENSE" ]] && cp -f "$WORKSPACE/LICENSE" "$LIC_OUT/RetroBox-LICENSE"
[[ -f "$WORKSPACE/platforms/THIRD_PARTY.md" ]] && cp -f "$WORKSPACE/platforms/THIRD_PARTY.md" "$LIC_OUT/THIRD_PARTY.md"
[[ -f "$WORKSPACE/platforms/macos/freebios/README.txt" ]] && cp -f "$WORKSPACE/platforms/macos/freebios/README.txt" "$LIC_OUT/freebios-README.txt"
for repo in "$SRC_ROOT"/*; do
  [[ -d "$repo" ]] || continue
  name="$(basename "$repo")"
  while IFS= read -r lf; do
    mkdir -p "$LIC_OUT/$name"
    cp -f "$lf" "$LIC_OUT/$name/$(basename "$lf")"
  done < <(find "$repo" -maxdepth 2 -type f \( -iname "LICENSE*" -o -iname "COPYING*" \) 2>/dev/null)
done
cat > "$LIC_OUT/CORES-PROVENANCE.txt" <<'EOF'
RetroBox Linux x86_64 core provenance (26 cores / 28 platforms):
- FCEUmm: libretro/libretro-fceumm (see fceumm/build.txt and source.tgz)
- Buildbot cores pinned by prototype/scripts/core-inputs-v1.json: https://buildbot.libretro.com/nightly/linux/x86_64/latest/
- Citra fork base: https://github.com/libretro/citra @ ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3
  Patches: prototype/scripts/citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds,resscale,hwasync,syncpresent}.patch
- FBNeo: https://github.com/libretro/FBNeo (+ fbneo-neomahjong-dip-offset.patch)
- Ruffle: https://github.com/JesseTG/ruffle_libretro (+ ruffle-libretro-wgpu-core-vulkan.patch, ruffle-libretro-navigator.patch, ruffle-libretro-audio.patch)
- FreeJ2ME: https://github.com/hex007/freej2me (+ freej2me-jdk9-compat.patch, freej2me-hide-dock.patch)
- Vita3K (PS Vita, opt-in / v0.3): https://github.com/WizzardSK/vita3k-libretro (branch libretro, Ubuntu 22.04 GLIBC <= 2.35)
- ParaLLEl GX2 / Cemu (Wii U, opt-in / v0.3): https://github.com/libretro/parallel-gx2 (branch libretro, Ubuntu 22.04 GLIBC <= 2.35)
  Patches: prototype/scripts/cemu-libretro-{04-addon-titles,06-runtime-mods,07-shader-warmup}.patch
EOF

# 剥离所有核心动态库冗余本地符号并审计 ELF 依赖与 GLIBC <= 2.35 上限
if command -v strip >/dev/null 2>&1; then
  for so in "$OUT_DIR"/*.so; do
    [[ -e "$so" ]] || continue
    [[ "$so" == */fceumm_libretro.so ]] && continue
    strip --strip-unneeded "$so" >/dev/null 2>&1 || true
  done
fi
if command -v readelf >/dev/null 2>&1; then
  for so in "$OUT_DIR"/*.so; do
    [[ -e "$so" ]] || continue
    while IFS= read -r needed; do
      case "$needed" in
        libc.so*|libm.so*|libmvec.so*|libdl.so*|libpthread.so*|librt.so*|libstdc++.so*|libgcc_s.so*|ld-linux-*|libz.so*|liblzma.so*|libGL.so*|libOpenGL.so*|libEGL.so*|libvulkan.so*|libX11.so*|libXext.so*|libXi.so*|libxcb*.so*|libudev.so*|libusb-1.0.so*|libasound.so*)
          ;;
        *)
          if [[ ! -f "$OUT_DIR/$needed" ]]; then
            echo "WARNING: $(basename "$so") references extra shared lib: $needed" >&2
          fi
          ;;
      esac
    done < <(readelf -d "$so" | sed -n 's/.*Shared library: \[\(.*\)\]/\1/p')
    while IFS= read -r gv; do
      ver="${gv#GLIBC_}"
      if [[ -n "$ver" && "$(printf '%s\n%s\n' "$ver" "$MAX_GLIBC" | sort -V | tail -n 1)" != "$MAX_GLIBC" ]]; then
        echo "ERROR: $(basename "$so") requires $gv (> GLIBC_$MAX_GLIBC)" >&2
        exit 1
      fi
    done < <(readelf -V "$so" 2>/dev/null | grep -oE 'GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?' | sort -u || true)
  done
  echo "[cores-linux] ELF shared library & GLIBC <= $MAX_GLIBC audit completed."
fi
