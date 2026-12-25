#!/usr/bin/env bash
set -euo pipefail

# 快速装配 macOS arm64 全 26 枚 Libretro 核心（28 平台）、libMoltenVK.dylib、
# PPSSPP/assets、freej2me-lr.jar 与 jlink 精简 JRE 至 platforms/macos/。
#
# 说明：
# - `build-cores.sh` 保留全部 21 枚上游源码完整构建流程；
# - 本脚本供 CI 与日常桌面开发使用：默认从 libretro buildbot 拉取标准/大型核心，
#   从源码编译带本地补丁的 FBNeo / Ruffle / FreeJ2ME（含 JAR），并按需调用
#   `build-citra-vulkan.sh`（设 BUILD_CITRA_VULKAN=1 时从源码重编 Vulkan 补丁版 Citra）。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
SRC_ROOT="$WORKSPACE/cores-src"
OUT_DIR="$WORKSPACE/platforms/macos"
JRE_OUT="$OUT_DIR/jre"

FILTER="${1:-all}"
FETCH_BUILDBOT="${FETCH_BUILDBOT:-1}"
BUILD_CITRA_VULKAN="${BUILD_CITRA_VULKAN:-0}"
BUILD_VITA3K="${BUILD_VITA3K:-0}"
BUILD_CEMU="${BUILD_CEMU:-0}"
SKIP_JRE="${SKIP_JRE:-0}"
JOBS="$(sysctl -n hw.ncpu 2>/dev/null || echo 4)"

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

BUILDBOT_BASE="https://buildbot.libretro.com/nightly/apple/osx/arm64/latest"
BUILDBOT_CORES=(
  fceumm_libretro.dylib
  melonds_libretro.dylib
  gambatte_libretro.dylib
  mgba_libretro.dylib
  snes9x_libretro.dylib
  genesis_plus_gx_libretro.dylib
  mednafen_pce_libretro.dylib
  mame2003_plus_libretro.dylib
  pcsx_rearmed_libretro.dylib
  ppsspp_libretro.dylib
  mednafen_wswan_libretro.dylib
  mednafen_ngp_libretro.dylib
  mednafen_pcfx_libretro.dylib
  mednafen_saturn_libretro.dylib
  stella2014_libretro.dylib
  mupen64plus_next_libretro.dylib
  parallel_dc_libretro.dylib
  picodrive_libretro.dylib
  dolphin_libretro.dylib
  pcsx2_libretro.dylib
  citra_libretro.dylib
)

if [[ "$FETCH_BUILDBOT" == "1" ]]; then
  echo "[cores-macos] Fetching nightly arm64 cores from Libretro buildbot -> $OUT_DIR"
  for dylib in "${BUILDBOT_CORES[@]}"; do
    [[ "$FILTER" != "all" && "$dylib" != *"$FILTER"* ]] && continue
    [[ "$dylib" == "citra_libretro.dylib" && "$BUILD_CITRA_VULKAN" == "1" ]] && continue
    tmp="/tmp/${dylib}.zip"
    curl -fsSL "$BUILDBOT_BASE/${dylib}.zip" -o "$tmp"
    unzip -oq "$tmp" -d "$OUT_DIR"
    rm -f "$tmp"
    strip -x "$OUT_DIR/$dylib" >/dev/null 2>&1 || true
    codesign -f -s - "$OUT_DIR/$dylib" >/dev/null 2>&1 || true
    echo "  + $dylib"
  done
fi

apply_patch_safe() {
  local repo="$1"
  local patch="$2"
  [[ -f "$patch" ]] || return 0
  if git -C "$repo" apply --check "$patch" 2>/dev/null; then
    git -C "$repo" apply "$patch"
  fi
}

if [[ "$BUILD_CITRA_VULKAN" == "1" && ( "$FILTER" == "all" || "$FILTER" == "citra" ) ]]; then
  bash "$SCRIPT_DIR/build-citra-vulkan.sh"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "fbneo" ]]; then
  fbneo_dir="$SRC_ROOT/fbneo"
  clone_pinned_repo https://github.com/libretro/FBNeo.git "$fbneo_dir" "$FBNEO_REV" --depth=1
  apply_patch_safe "$fbneo_dir" "$SCRIPT_DIR/fbneo-neomahjong-dip-offset.patch"
  make -C "$fbneo_dir/src/burner/libretro" platform=osx ARCH=arm64 -j"$JOBS"
  cp -f "$fbneo_dir/src/burner/libretro/fbneo_libretro.dylib" "$OUT_DIR/"
  strip -x "$OUT_DIR/fbneo_libretro.dylib" >/dev/null 2>&1 || true
  codesign -f -s - "$OUT_DIR/fbneo_libretro.dylib" >/dev/null 2>&1 || true
fi

if [[ "$FILTER" == "all" || "$FILTER" == "ruffle" ]]; then
  ruffle_dir="$SRC_ROOT/ruffle"
  clone_pinned_repo https://github.com/JesseTG/ruffle_libretro.git "$ruffle_dir" "$RUFFLE_REV" --recursive --depth=1
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-wgpu-core-vulkan.patch"
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-navigator.patch"
  # 上游旧依赖存在编译警告，不能继承工作区 RUSTFLAGS="-D warnings"。
  (cd "$ruffle_dir" && env -u RUSTFLAGS cargo build --release -p ruffle_libretro)
  cp -f "$ruffle_dir/target/release/libruffle_libretro.dylib" "$OUT_DIR/ruffle_libretro.dylib"
  strip -x "$OUT_DIR/ruffle_libretro.dylib" >/dev/null 2>&1 || true
  python3 "$SCRIPT_DIR/fix-macho-string-align.py" "$OUT_DIR/ruffle_libretro.dylib"
  codesign -f -s - "$OUT_DIR/ruffle_libretro.dylib" >/dev/null 2>&1 || true
fi

if [[ "$FILTER" == "all" || "$FILTER" == "freej2me" ]]; then
  j2me_dir="$SRC_ROOT/freej2me"
  clone_pinned_repo https://github.com/hex007/freej2me.git "$j2me_dir" "$FREEJ2ME_REV" --depth=1
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-macos.patch"
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-jdk9-compat.patch"
  apply_patch_safe "$j2me_dir" "$SCRIPT_DIR/freej2me-hide-dock.patch"
  make -C "$j2me_dir/src/libretro" platform=osx NOUNIVERSAL=1 CC="clang -std=gnu17 -arch arm64" CXX="clang++ -arch arm64" -j"$JOBS"
  cp -f "$j2me_dir/src/libretro/freej2me_libretro.dylib" "$OUT_DIR/"
  strip -x "$OUT_DIR/freej2me_libretro.dylib" >/dev/null 2>&1 || true
  codesign -f -s - "$OUT_DIR/freej2me_libretro.dylib" >/dev/null 2>&1 || true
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
    ccache_args=()
    if ! command -v ccache >/dev/null 2>&1; then
      ccache_args=(-DCMAKE_C_COMPILER_LAUNCHER= -DCMAKE_CXX_COMPILER_LAUNCHER=)
    fi
    cmake --preset ci-macos-arm64 -DBUILD_LIBRETRO=ON -DCMAKE_OSX_DEPLOYMENT_TARGET=15.0 "${ccache_args[@]}"
    cmake --build build/ci-macos-arm64 --config Release --target vita3k_libretro -j"$JOBS"
    built="$(find build/ci-macos-arm64 -name 'vita3k_libretro.dylib' | grep -i release | head -n 1 || true)"
    [[ -n "$built" ]] || built="$(find build/ci-macos-arm64 -name 'vita3k_libretro.dylib' | head -n 1 || true)"
    [[ -n "$built" ]] || { echo "ERROR: vita3k_libretro.dylib missing after build" >&2; exit 1; }
    cp -f "$built" "$OUT_DIR/vita3k_libretro.dylib"
    strip -x "$OUT_DIR/vita3k_libretro.dylib" >/dev/null 2>&1 || true
    codesign -f -s - "$OUT_DIR/vita3k_libretro.dylib" >/dev/null 2>&1 || true
    echo "  + vita3k_libretro.dylib"
  )
fi

if [[ "$FILTER" == "cemu" || ( "$BUILD_CEMU" == "1" && "$FILTER" == "all" ) ]]; then
  cemu_dir="$SRC_ROOT/parallel-gx2"
  clone_pinned_repo https://github.com/libretro/parallel-gx2.git "$cemu_dir" "$CEMU_REV" --recursive --depth=1 -b libretro
  (
    cd "$cemu_dir"
    git submodule update --init --recursive --depth=1
    for patch in "$SCRIPT_DIR"/cemu-libretro-*.patch; do
      [[ -f "$patch" ]] && apply_patch_safe "$cemu_dir" "$patch"
    done
    MACOS_MINVER=15.0 MACOSX_DEPLOYMENT_TARGET=15.0 make -j"$JOBS" platform=osx arch=arm64
    built="$(find . -maxdepth 2 -name 'parallel_gx2_libretro.dylib' -o -name 'cemu_libretro.dylib' | head -n 1 || true)"
    [[ -n "$built" ]] || { echo "ERROR: parallel_gx2_libretro.dylib missing after build" >&2; exit 1; }
    cp -f "$built" "$OUT_DIR/cemu_libretro.dylib"
    strip -x "$OUT_DIR/cemu_libretro.dylib" >/dev/null 2>&1 || true
    codesign -f -s - "$OUT_DIR/cemu_libretro.dylib" >/dev/null 2>&1 || true
    echo "  + cemu_libretro.dylib"
  )
fi

# 准备 PPSSPP 必需开源 assets 与 Homebrew libMoltenVK.dylib（供 CI 与本地洁净环境）
if [[ ! -d "$OUT_DIR/PPSSPP/assets" ]]; then
  ppsspp_dir="$SRC_ROOT/ppsspp-assets"
  clone_pinned_repo https://github.com/libretro/ppsspp.git "$ppsspp_dir" "$PPSSPP_REV" --depth=1 --filter=blob:none --sparse
  git -C "$ppsspp_dir" sparse-checkout set assets
  mkdir -p "$OUT_DIR/PPSSPP"
  cp -R "$ppsspp_dir/assets" "$OUT_DIR/PPSSPP/assets"
fi

if [[ ! -f "$OUT_DIR/libMoltenVK.dylib" ]] && command -v brew >/dev/null 2>&1; then
  mvk_prefix="$(brew --prefix molten-vk 2>/dev/null || true)"
  if [[ -n "$mvk_prefix" && -f "$mvk_prefix/lib/libMoltenVK.dylib" ]]; then
    cp -f "$mvk_prefix/lib/libMoltenVK.dylib" "$OUT_DIR/libMoltenVK.dylib"
    codesign -f -s - "$OUT_DIR/libMoltenVK.dylib" >/dev/null 2>&1 || true
    echo "  + libMoltenVK.dylib (from Homebrew)"
  fi
fi

if [[ "$SKIP_JRE" != "1" ]] && command -v jlink >/dev/null 2>&1; then
  echo "[cores-macos] Building trimmed JRE with jlink -> $JRE_OUT"
  rm -rf "$JRE_OUT"
  jlink \
    --add-modules java.base,java.desktop,java.logging,java.naming \
    --strip-debug --no-man-pages --no-header-files --compress=zip-6 \
    --output "$JRE_OUT"
fi

if [[ "$FILTER" == "all" ]]; then
  expected_list=("${BUILDBOT_CORES[@]}" fbneo_libretro.dylib ruffle_libretro.dylib freej2me_libretro.dylib)
  [[ "$BUILD_VITA3K" == "1" ]] && expected_list+=(vita3k_libretro.dylib)
  [[ "$BUILD_CEMU" == "1" ]] && expected_list+=(cemu_libretro.dylib)
  missing=0
  for expected in "${expected_list[@]}"; do
    if [[ ! -f "$OUT_DIR/$expected" ]]; then
      echo "ERROR: missing expected macOS core: $OUT_DIR/$expected" >&2
      missing=$((missing + 1))
    fi
  done
  [[ "$missing" -eq 0 ]] || exit 1
  echo "[cores-macos] Verified ${#expected_list[@]} macOS core(s) under $OUT_DIR"
fi

# 归档开源许可证与核心构建溯源清单（LEGAL-001）
LIC_OUT="$OUT_DIR/licenses"
rm -rf "$LIC_OUT"
mkdir -p "$LIC_OUT"
[[ -f "$WORKSPACE/LICENSE" ]] && cp -f "$WORKSPACE/LICENSE" "$LIC_OUT/RetroBox-LICENSE"
[[ -f "$WORKSPACE/platforms/THIRD_PARTY.md" ]] && cp -f "$WORKSPACE/platforms/THIRD_PARTY.md" "$LIC_OUT/THIRD_PARTY.md"
[[ -f "$OUT_DIR/MoltenVK-LICENSE" ]] && cp -f "$OUT_DIR/MoltenVK-LICENSE" "$LIC_OUT/MoltenVK-LICENSE"
[[ -f "$OUT_DIR/freebios/README.txt" ]] && cp -f "$OUT_DIR/freebios/README.txt" "$LIC_OUT/freebios-README.txt"
for repo in "$SRC_ROOT"/*; do
  [[ -d "$repo" ]] || continue
  name="$(basename "$repo")"
  while IFS= read -r lf; do
    mkdir -p "$LIC_OUT/$name"
    cp -f "$lf" "$LIC_OUT/$name/$(basename "$lf")"
  done < <(find "$repo" -maxdepth 2 -type f \( -iname "LICENSE*" -o -iname "COPYING*" \) 2>/dev/null)
done
cat > "$LIC_OUT/CORES-PROVENANCE.txt" <<'EOF'
RetroBox macOS arm64 core provenance (26 cores / 28 platforms):
- Buildbot nightly cores: https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/
- Citra (Vulkan patches): https://github.com/libretro/citra @ ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3
  Patches: prototype/scripts/citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds}.patch
- FBNeo: https://github.com/libretro/FBNeo (+ fbneo-neomahjong-dip-offset.patch)
- Ruffle: https://github.com/JesseTG/ruffle_libretro (+ ruffle-libretro-wgpu-core-vulkan.patch, ruffle-libretro-navigator.patch)
- FreeJ2ME: https://github.com/hex007/freej2me (+ freej2me-{macos,jdk9-compat,hide-dock}.patch)
- Vita3K (PS Vita, opt-in / v0.3): https://github.com/WizzardSK/vita3k-libretro (branch libretro, macOS 15.0+)
- ParaLLEl GX2 / Cemu (Wii U, opt-in / v0.3): https://github.com/libretro/parallel-gx2 (branch libretro, macOS 15.0+)
  Patches: prototype/scripts/cemu-libretro-{01-metal-headless,02-metal-backend}.patch
EOF
