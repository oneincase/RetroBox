#!/usr/bin/env bash
set -euo pipefail

# 构建或拉取 Linux x86_64 全 26 枚 Libretro 核心（覆盖 28 平台）至 platforms/linux/，
# 并构建 jlink 精简 JRE（platforms/linux/jre）与 FreeJ2ME jar、审计 .so 运行库依赖。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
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

FBNEO_REV="${FBNEO_REV:-a559778bdc4566fe6fa6c27947a320200faf7778}"
RUFFLE_REV="${RUFFLE_REV:-e7a2498f8791ad286e3772cf199814b1722bb75f}"
FREEJ2ME_REV="${FREEJ2ME_REV:-eb4ac87e9a0b212ba701691eb67ee4892b2b1173}"
VITA3K_REV="${VITA3K_REV:-ce7eba3f2e15b0d300730075f2b0acb16af9495f}"
CEMU_REV="${CEMU_REV:-4276022ee50d1164c0c224b99d7dc9b1bca268cd}"
PPSSPP_REV="${PPSSPP_REV:-7b4ddb426bbe9e287bb7f19b0cfaebb4ea0d41d8}"

mkdir -p "$SRC_ROOT" "$OUT_DIR"

clone_pinned_repo() {
  local url="$1"
  local dir="$2"
  local rev="$3"
  shift 3
  if [[ ! -d "$dir/.git" ]]; then
    git clone "$@" "$url" "$dir"
  fi
  (
    cd "$dir"
    git fetch --depth 1 origin "$rev"
    git checkout -q "$rev"
  )
}

# 校验 FreeJ2ME patch 含 __APPLE__ 守卫
if [[ -f "$SCRIPT_DIR/freej2me-hide-dock.patch" ]] && ! grep -q "#ifdef __APPLE__" "$SCRIPT_DIR/freej2me-hide-dock.patch"; then
  echo "ERROR: freej2me-hide-dock.patch must guard UIElement with #ifdef __APPLE__" >&2
  exit 1
fi

BUILDBOT_BASE="https://buildbot.libretro.com/nightly/linux/x86_64/latest"
BUILDBOT_CORES=(
  fceumm_libretro.so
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

if [[ "$FETCH_BUILDBOT" == "1" ]]; then
  echo "[cores-linux] Fetching nightly x86_64 cores from Libretro buildbot -> $OUT_DIR"
  for so in "${BUILDBOT_CORES[@]}"; do
    [[ "$FILTER" != "all" && "$so" != *"$FILTER"* ]] && continue
    [[ "$so" == "citra_libretro.so" && "$BUILD_CITRA_VULKAN" == "1" ]] && continue
    tmp="/tmp/${so}.zip"
    curl -fsSL "$BUILDBOT_BASE/${so}.zip" -o "$tmp"
    unzip -oq "$tmp" -d "$OUT_DIR"
    rm -f "$tmp"
    echo "  + $so"
  done
fi

if [[ "$BUILD_CITRA_VULKAN" == "1" && ( "$FILTER" == "all" || "$FILTER" == "citra" ) ]]; then
  citra_dir="$SRC_ROOT/citra-libretro"
  if [[ ! -d "$citra_dir/.git" ]]; then
    git clone --depth=1 https://github.com/libretro/citra.git "$citra_dir"
    (cd "$citra_dir" && git fetch --depth=1 origin ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3 \
      && git checkout -q ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3)
  fi
  (
    cd "$citra_dir"
    git submodule update --init --recursive --depth=1
    if ! git apply --reverse --check "$SCRIPT_DIR/citra-libretro-reload3ds.patch" >/dev/null 2>&1; then
      for name in macos-vulkan queue validation savestate devicelost d16rg8 swshaders reload3ds; do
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
    ninja -C build-linux -j"$(nproc)" citra_libretro
    cp -f build-linux/citra_libretro.so "$OUT_DIR/citra_libretro.so"
  )
fi

apply_patch_safe() {
  local repo="$1"
  local patch="$2"
  [[ -f "$patch" ]] || return 0
  if git -C "$repo" apply --check "$patch" 2>/dev/null; then
    git -C "$repo" apply "$patch"
  fi
}

if [[ "$FILTER" == "all" || "$FILTER" == "fbneo" ]]; then
  fbneo_dir="$SRC_ROOT/FBNeo"
  clone_pinned_repo https://github.com/libretro/FBNeo.git "$fbneo_dir" "$FBNEO_REV" --depth=1
  apply_patch_safe "$fbneo_dir" "$SCRIPT_DIR/fbneo-neomahjong-dip-offset.patch"
  make -C "$fbneo_dir/src/burner/libretro" -j"$(nproc)"
  cp -f "$fbneo_dir/src/burner/libretro/fbneo_libretro.so" "$OUT_DIR/"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "ruffle" ]]; then
  ruffle_dir="$SRC_ROOT/ruffle_libretro"
  clone_pinned_repo https://github.com/JesseTG/ruffle_libretro.git "$ruffle_dir" "$RUFFLE_REV" --recursive --depth=1
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-wgpu-core-vulkan.patch"
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-navigator.patch"
  (cd "$ruffle_dir" && env -u RUSTFLAGS cargo build --release -p ruffle_libretro)
  cp -f "$ruffle_dir/target/release/libruffle_libretro.so" "$OUT_DIR/ruffle_libretro.so"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "freej2me" ]]; then
  j2me_dir="$SRC_ROOT/freej2me"
  clone_pinned_repo https://github.com/hex007/freej2me.git "$j2me_dir" "$FREEJ2ME_REV" --depth=1
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-jdk9-compat.patch"
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-hide-dock.patch"
  make -C "$j2me_dir/src/libretro" CC="gcc -std=gnu17" -j"$(nproc)"
  cp -f "$j2me_dir/src/libretro/freej2me_libretro.so" "$OUT_DIR/"
  if command -v ant >/dev/null 2>&1; then
    (cd "$j2me_dir" && ant)
    if [[ -f "$j2me_dir/build/freej2me-lr.jar" ]]; then
      cp -f "$j2me_dir/build/freej2me-lr.jar" "$OUT_DIR/freej2me-lr.jar"
    fi
  else
    echo "WARNING: ant not found; skipped freej2me-lr.jar build." >&2
  fi
fi

if [[ "$FILTER" == "vita3k" || ( "$BUILD_VITA3K" == "1" && "$FILTER" == "all" ) ]]; then
  vita3k_dir="$SRC_ROOT/vita3k-libretro"
  clone_pinned_repo https://github.com/WizzardSK/vita3k-libretro.git "$vita3k_dir" "$VITA3K_REV" --recursive --depth=1 -b libretro
  (
    cd "$vita3k_dir"
    git submodule update --init --recursive --depth=1
    cc="${CC:-$(command -v clang-20 || command -v clang || true)}"
    cxx="${CXX:-$(command -v clang++-20 || command -v clang++ || true)}"
    [[ -n "$cc" && -n "$cxx" ]] || { echo "ERROR: Vita3K requires clang-20/clang++-20 (C++23)" >&2; exit 1; }
    cmake --preset linux-ninja-clang -DBUILD_LIBRETRO=ON \
      -DCMAKE_C_COMPILER="$cc" -DCMAKE_CXX_COMPILER="$cxx" \
      -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DCMAKE_LINKER_TYPE=LLD \
      -DCMAKE_SHARED_LINKER_FLAGS=-Wl,-Bsymbolic -DVITA3K_FORCE_CUSTOM_BOOST=ON
    cmake --build build/linux-ninja-clang --config Release --target vita3k_libretro -j"$(nproc)"
    built="$(find build/linux-ninja-clang -name 'vita3k_libretro.so' | grep -i release | head -n 1 || true)"
    [[ -n "$built" ]] || built="$(find build/linux-ninja-clang -name 'vita3k_libretro.so' | head -n 1 || true)"
    [[ -n "$built" ]] || { echo "ERROR: vita3k_libretro.so missing after build" >&2; exit 1; }
    strip --strip-unneeded "$built" || true
    cp -f "$built" "$OUT_DIR/vita3k_libretro.so"
    echo "  + vita3k_libretro.so"
  )
fi

if [[ "$FILTER" == "cemu" || ( "$BUILD_CEMU" == "1" && "$FILTER" == "all" ) ]]; then
  cemu_dir="$SRC_ROOT/parallel-gx2"
  clone_pinned_repo https://github.com/libretro/parallel-gx2.git "$cemu_dir" "$CEMU_REV" --recursive --depth=1 -b libretro
  (
    cd "$cemu_dir"
    git submodule update --init --recursive --depth=1
    if [[ -f "$SCRIPT_DIR/cemu-libretro-04-addon-titles.patch" ]] && git -C "$cemu_dir" apply --check "$SCRIPT_DIR/cemu-libretro-04-addon-titles.patch" 2>/dev/null; then
      git -C "$cemu_dir" apply "$SCRIPT_DIR/cemu-libretro-04-addon-titles.patch"
    fi
    cc="${CC:-$(command -v gcc-12 || command -v gcc || true)}"
    cxx="${CXX:-$(command -v g++-12 || command -v g++ || true)}"
    make -j"$(nproc)" CC="$cc" CXX="$cxx" LDFLAGS="-static-libgcc -static-libstdc++"
    built="$(find . -maxdepth 2 -name 'parallel_gx2_libretro.so' -o -name 'cemu_libretro.so' | head -n 1 || true)"
    [[ -n "$built" ]] || { echo "ERROR: parallel_gx2_libretro.so missing after build" >&2; exit 1; }
    strip --strip-unneeded "$built" || true
    cp -f "$built" "$OUT_DIR/cemu_libretro.so"
    echo "  + cemu_libretro.so"
  )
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
  expected_list=("${BUILDBOT_CORES[@]}" fbneo_libretro.so ruffle_libretro.so freej2me_libretro.so)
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
rm -rf "$LIC_OUT"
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
- Buildbot nightly cores: https://buildbot.libretro.com/nightly/linux/x86_64/latest/
- Citra fork base: https://github.com/libretro/citra @ ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3
  Patches: prototype/scripts/citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds}.patch
- FBNeo: https://github.com/libretro/FBNeo (+ fbneo-neomahjong-dip-offset.patch)
- Ruffle: https://github.com/JesseTG/ruffle_libretro (+ ruffle-libretro-wgpu-core-vulkan.patch, ruffle-libretro-navigator.patch)
- FreeJ2ME: https://github.com/hex007/freej2me (+ freej2me-jdk9-compat.patch, freej2me-hide-dock.patch)
- Vita3K (PS Vita, opt-in / v0.3): https://github.com/WizzardSK/vita3k-libretro (branch libretro, Ubuntu 22.04 GLIBC <= 2.35)
- ParaLLEl GX2 / Cemu (Wii U, opt-in / v0.3): https://github.com/libretro/parallel-gx2 (branch libretro, Ubuntu 22.04 GLIBC <= 2.35)
EOF

# 剥离所有核心动态库冗余本地符号并审计 ELF 依赖与 GLIBC <= 2.35 上限
if command -v strip >/dev/null 2>&1; then
  for so in "$OUT_DIR"/*.so; do
    [[ -e "$so" ]] || continue
    strip --strip-unneeded "$so" >/dev/null 2>&1 || true
  done
fi
if command -v readelf >/dev/null 2>&1; then
  for so in "$OUT_DIR"/*.so; do
    [[ -e "$so" ]] || continue
    while IFS= read -r needed; do
      case "$needed" in
        libc.so*|libm.so*|libdl.so*|libpthread.so*|librt.so*|libstdc++.so*|libgcc_s.so*|ld-linux-*|libz.so*|libGL.so*|libOpenGL.so*|libEGL.so*|libvulkan.so*|libX11.so*|libasound.so*)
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
