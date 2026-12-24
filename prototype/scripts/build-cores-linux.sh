#!/usr/bin/env bash
set -euo pipefail

# 构建或拉取 Linux x86_64 全 24 枚 Libretro 核心（覆盖 26 平台）至 platforms/linux/，
# 并构建 jlink 精简 JRE（platforms/linux/jre）与 FreeJ2ME jar、审计 .so 运行库依赖。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
SRC_ROOT="$WORKSPACE/cores-src"
OUT_DIR="$WORKSPACE/platforms/linux-x86_64"
JRE_OUT="$OUT_DIR/jre"

FILTER="${1:-all}"
FETCH_BUILDBOT="${FETCH_BUILDBOT:-0}"
SKIP_JRE="${SKIP_JRE:-0}"

mkdir -p "$SRC_ROOT" "$OUT_DIR"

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
    tmp="/tmp/${so}.zip"
    curl -fsSL "$BUILDBOT_BASE/${so}.zip" -o "$tmp"
    unzip -oq "$tmp" -d "$OUT_DIR"
    rm -f "$tmp"
    echo "  + $so"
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

if [[ "$FILTER" == "all" || "$FILTER" == "fbneo" ]]; then
  fbneo_dir="$SRC_ROOT/FBNeo"
  if [[ ! -d "$fbneo_dir" ]]; then
    git clone --depth=1 https://github.com/libretro/FBNeo.git "$fbneo_dir"
  fi
  apply_patch_safe "$fbneo_dir" "$SCRIPT_DIR/fbneo-neomahjong-dip-offset.patch"
  make -C "$fbneo_dir/src/burner/libretro" -j"$(nproc)"
  cp -f "$fbneo_dir/src/burner/libretro/fbneo_libretro.so" "$OUT_DIR/"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "ruffle" ]]; then
  ruffle_dir="$SRC_ROOT/ruffle_libretro"
  if [[ ! -d "$ruffle_dir" ]]; then
    git clone --recursive --depth=1 https://github.com/JesseTG/ruffle_libretro.git "$ruffle_dir"
  fi
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-wgpu-core-vulkan.patch"
  apply_patch_safe "$ruffle_dir" "$SCRIPT_DIR/ruffle-libretro-navigator.patch"
  (cd "$ruffle_dir" && env -u RUSTFLAGS cargo build --release -p ruffle_libretro)
  cp -f "$ruffle_dir/target/release/libruffle_libretro.so" "$OUT_DIR/ruffle_libretro.so"
fi

if [[ "$FILTER" == "all" || "$FILTER" == "freej2me" ]]; then
  j2me_dir="$SRC_ROOT/freej2me"
  if [[ ! -d "$j2me_dir" ]]; then
    git clone --depth=1 https://github.com/hex007/freej2me.git "$j2me_dir"
  fi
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

if [[ ! -d "$OUT_DIR/PPSSPP/assets" ]]; then
  ppsspp_dir="$SRC_ROOT/ppsspp-assets"
  if [[ ! -d "$ppsspp_dir" ]]; then
    git clone --depth=1 --filter=blob:none --sparse https://github.com/libretro/ppsspp.git "$ppsspp_dir"
    git -C "$ppsspp_dir" sparse-checkout set assets
  fi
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
  missing=0
  for expected in "${BUILDBOT_CORES[@]}" fbneo_libretro.so ruffle_libretro.so freej2me_libretro.so; do
    if [[ ! -f "$OUT_DIR/$expected" ]]; then
      echo "ERROR: missing expected Linux core: $OUT_DIR/$expected" >&2
      missing=$((missing + 1))
    fi
  done
  [[ "$missing" -eq 0 ]] || exit 1
  echo "[cores-linux] Verified all 24 Linux cores under $OUT_DIR"
fi

# 审计 .so 动态库依赖：严禁引入未随包自带的非标准桌面依赖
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
  done
  echo "[cores-linux] ELF shared library audit completed."
fi
