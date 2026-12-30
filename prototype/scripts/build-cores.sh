#!/bin/bash
# 从 libretro 上游源码编译 S 级平台核心（macOS arm64）。
# 优先委托给 RETROBOX_CORE_DIR 或同级 ../RetroBoxCore/scripts/build-cores.sh（可通过 RETROBOX_FORCE_LOCAL_CORES=1 禁用）。
_retrobox_root="$(cd "$(dirname "$0")/../.." && pwd)"
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$_retrobox_root/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/build-cores.sh" ]]; then
    exec bash "$_core_repo/scripts/build-cores.sh" "$@"
  fi
fi
# 用法：scripts/build-cores.sh [核心名...]（默认全部）
# 产物放入 platforms/macos/（*.dylib 已被 .gitignore 排除，不入库）。
# 源码克隆到仓库根目录 cores-src/（同样不入库）。
#
# 各核心构建方式：
#   gambatte        make -f Makefile.libretro platform=osx
#   snes9x          make -C libretro platform=osx
#   genesis_plus_gx make -f Makefile.libretro platform=osx
#   beetle_pce      make platform=osx（克隆后需修补 zlib K&R 定义）
#   fbneo           补丁 + make -C src/burner/libretro platform=osx ARCH=arm64
#                   （fbneo-neomahjong-dip-offset.patch：修 neomahjongDIPList 偏移
#                   0x2C→0x19 对齐 neogeoInputInfo，并为 DIP 索引补越界防护）
#   mgba            cmake -DBUILD_LIBRETRO=ON（上游已移除 Makefile 构建）
#   pcsx_rearmed    make -f Makefile.libretro platform=osx
#   ppsspp          cmake -DLIBRETRO=ON（需先拉 submodule，含平台预编译 ffmpeg）
#   beetle_wswan / beetle-ngp / beetle-pcfx / beetle-saturn / stella2014   make platform=osx ARCH=arm64
#   mupen64plus-nx  make platform=osx ARCH=arm64（先修 libpng fp.h 与 zlib K&R/fdopen）
#   parallel-dc     make platform=osx arch=arm（注意是小写 arch=arm：Apple silicon）
#   picodrive       make -f Makefile.libretro platform=osx ARCHFLAGS="-arch arm64"（需 submodule）
#   dolphin         cmake -DLIBRETRO=ON（Dolphin 体量大；本项目用的是 buildbot 的 osx/arm64 预编译）
#   3DS `citra-libretro`（Vulkan 实验路径）无自动配方；用 prototype/scripts/build-citra-vulkan.sh + prototype/scripts/citra-libretro-macos-vulkan.patch（见 docs/kickoff-status-v1.0.md v0.5.43）
#   pcsx2           cmake -DLIBRETRO=ON（libretro/pcsx2 fork；体量大，失败时参考
#                   buildbot ps2_build.sh 或直接取 nightly/apple/osx-arm64 预编译）
#   ruffle          社区 libretro 端口 JesseTG/ruffle_libretro：先打
#                   ruffle-libretro-wgpu-core-vulkan.patch（wgpu 0.16 的
#                   wgpu-core 需显式开 vulkan feature），cargo build --release，
#                   再用 prototype/scripts/fix-macho-string-align.py 修 macOS 27 ld 的 LINKEDIT
#                   string pool 对齐（否则 dyld 拒绝加载）并 ad-hoc 签名
#   freej2me        补丁 + make + ant（上游 hex007/freej2me；macOS 需
#                   prototype/scripts/freej2me-macos.patch——上游 POSIX 分支写成
#                   `#ifdef __linux__`，macOS 全部落空；dylib 只是 C 桥，
#                   运行时还需 ant 产出的 freej2me-lr.jar 放 BIOS 目录，
#                   并要求 PATH 上有 JDK 8+ 的 java）
set -u
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SRC="$ROOT/cores-src"
OUT="$ROOT/platforms/macos"
JOBS="$(sysctl -n hw.ncpu 2>/dev/null || echo 4)"
mkdir -p "$SRC" "$OUT"

declare -a CORES=(
  "fceumm|pinned|fceumm_libretro.dylib"
  "gambatte|https://github.com/libretro/Gambatte-libretro.git|gambatte_libretro.dylib"
  "mgba|https://github.com/libretro/mgba.git|mgba_libretro.dylib"
  "snes9x|https://github.com/libretro/snes9x.git|snes9x_libretro.dylib"
  "genesis_plus_gx|https://github.com/libretro/Genesis-Plus-GX.git|genesis_plus_gx_libretro.dylib"
  "beetle_pce|https://github.com/libretro/beetle-pce-libretro.git|mednafen_pce_libretro.dylib"
  "fbneo|https://github.com/libretro/FBNeo.git|fbneo_libretro.dylib"
  "mame2003p|https://github.com/libretro/mame2003-plus-libretro.git|mame2003_plus_libretro.dylib"
  "pcsx_rearmed|https://github.com/libretro/pcsx_rearmed.git|pcsx_rearmed_libretro.dylib"
  "ppsspp|https://github.com/libretro/ppsspp.git|ppsspp_libretro.dylib"
  "beetle_wswan|https://github.com/libretro/beetle-wswan-libretro.git|mednafen_wswan_libretro.dylib"
  "beetle-ngp-libretro|https://github.com/libretro/beetle-ngp-libretro.git|mednafen_ngp_libretro.dylib"
  "beetle-pcfx-libretro|https://github.com/libretro/beetle-pcfx-libretro.git|mednafen_pcfx_libretro.dylib"
  "beetle-saturn-libretro|https://github.com/libretro/beetle-saturn-libretro.git|mednafen_saturn_libretro.dylib"
  "stella2014-libretro|https://github.com/libretro/stella2014-libretro.git|stella2014_libretro.dylib"
  "mupen64plus-libretro-nx|https://github.com/libretro/mupen64plus-libretro-nx.git|mupen64plus_next_libretro.dylib"
  "parallel-dc|https://github.com/libretro/parallel-dc.git|parallel_dc_libretro.dylib"
  "picodrive|https://github.com/libretro/picodrive.git|picodrive_libretro.dylib"
  "dolphin|https://github.com/libretro/dolphin.git|dolphin_libretro.dylib"
  "pcsx2|https://github.com/libretro/pcsx2.git|pcsx2_libretro.dylib"
  "ruffle|https://github.com/JesseTG/ruffle_libretro.git|ruffle_libretro.dylib"
  "freej2me|https://github.com/hex007/freej2me.git|freej2me_libretro.dylib"
)

WANT=("$@")
if [ ${#WANT[@]} -eq 0 ]; then
  WANT=($(for c in "${CORES[@]}"; do echo "${c%%|*}"; done))
fi

FAILED=()
for entry in "${CORES[@]}"; do
  IFS='|' read -r name repo dylib <<<"$entry"
  skip=true
  for w in "${WANT[@]}"; do [ "$w" = "$name" ] && skip=false; done
  $skip && continue

  if [[ "$name" == fceumm ]]; then
    bash "$ROOT/prototype/scripts/build-fceumm.sh" macos "$OUT" "$OUT/licenses" || FAILED+=("fceumm")
    continue
  fi
  echo "=== [$name] clone: $repo"
  if [ ! -d "$SRC/$name" ]; then
    git clone --depth 1 "$repo" "$SRC/$name" || { FAILED+=("$name(clone)"); continue; }
  fi

  case "$name" in
    gambatte|genesis_plus_gx)
      echo "=== [$name] build (make)"
      (cd "$SRC/$name" && make -f Makefile.libretro platform=osx ARCH=arm64 -j"$JOBS") ;;
    snes9x)
      echo "=== [$name] build (make -C libretro)"
      (cd "$SRC/$name" && make -C libretro platform=osx ARCH=arm64 -j"$JOBS") ;;
    beetle_pce)
      echo "=== [$name] patch zlib (K&R 定义与 fdopen 宏冲突，新版 Xcode clang 已移除)"
      sed -i '' -e 's/const char \* ZEXPORT zError(err)/const char * ZEXPORT zError(int err)/' \
                -e '/^const char \* ZEXPORT zError(int err)$/{n;/^    int err;$/d;}' \
        "$SRC/$name/deps/zlib-1.2.11/zutil.c"
      sed -i '' 's/^#      ifndef fdopen$/#      if 0 \/* patched: collides with macOS SDK fdopen declaration *\//' \
        "$SRC/$name/deps/zlib-1.2.11/zutil.h"
      echo "=== [$name] build (make)"
      (cd "$SRC/$name" && make platform=osx ARCH=arm64 -j"$JOBS") ;;
    fbneo)
      echo "=== [$name] patch NeoGeo mahjong DIP offset & bounds guard"
      (cd "$SRC/$name" && if ! git apply --reverse --check "$ROOT/prototype/scripts/fbneo-neomahjong-dip-offset.patch" >/dev/null 2>&1; then git apply "$ROOT/prototype/scripts/fbneo-neomahjong-dip-offset.patch"; fi)
      echo "=== [$name] build (make -C src/burner/libretro)"
      (cd "$SRC/$name" && make -C src/burner/libretro platform=osx ARCH=arm64 -j"$JOBS") ;;
    mame2003p)
      echo "=== [$name] patch zlib fdopen macro (同 beetle_pce 问题)"
      sed -i '' 's/^#      ifndef fdopen$/#      if 0 \/* patched: collides with macOS SDK fdopen declaration *\//' \
        "$SRC/$name/src/lib/zlib/zutil.h"
      echo "=== [$name] build (make)"
      (cd "$SRC/$name" && make platform=osx ARCH=arm64 -j"$JOBS") ;;
    mgba)
      echo "=== [$name] build (cmake BUILD_LIBRETRO)"
      cmake -S "$SRC/$name" -B "$SRC/$name/build-libretro" \
        -DBUILD_LIBRETRO=ON -DSKIP_LIBRARY=ON -DBUILD_QT=OFF -DBUILD_SDL=OFF \
        -DBUILD_TESTS=OFF -DBUILD_EXAMPLE=OFF -DBUILD_PYTHON=OFF -DBUILD_SUITE=OFF \
        -DBUILD_TOOLS=OFF -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 >/dev/null \
        && cmake --build "$SRC/$name/build-libretro" -j"$JOBS" ;;
    pcsx_rearmed)
      echo "=== [$name] build (make -f Makefile.libretro)"
      (cd "$SRC/$name" && make -f Makefile.libretro platform=osx ARCH=arm64 -j"$JOBS") ;;
    ppsspp)
      # submodule 含平台预编译 ffmpeg，首次拉取较慢（约数百 MB）。
      echo "=== [$name] submodules（预编译 ffmpeg，首次较慢）"
      (cd "$SRC/$name" && git submodule update --init --depth 1)
      echo "=== [$name] build (cmake LIBRETRO=ON)"
      cmake -S "$SRC/$name" -B "$SRC/$name/build-libretro" \
        -DLIBRETRO=ON -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 >/dev/null \
        && cmake --build "$SRC/$name/build-libretro" -j"$JOBS" ;;
    beetle_wswan|beetle-ngp-libretro|beetle-pcfx-libretro|beetle-saturn-libretro|stella2014-libretro)
      echo "=== [$name] build (make)"
      (cd "$SRC/$name" && make -j"$JOBS" platform=osx ARCH=arm64) ;;
    mupen64plus-libretro-nx)
      echo "=== [$name] patch libpng fp.h + zlib K&R/fdopen (新版 macOS SDK 已移除)"
      sed -i '' 's/defined(THINK_C) || defined(__SC__) || defined(TARGET_OS_MAC)/defined(THINK_C) || defined(__SC__)/' \
        "$SRC/$name/custom/dependencies/libpng/pngpriv.h"
      sed -i '' -e 's/const char \* ZEXPORT zError(err)/const char * ZEXPORT zError(int err)/' \
                -e '/^const char \* ZEXPORT zError(int err)$/{n;/^    int err;$/d;}' \
        "$SRC/$name/custom/dependencies/libzlib/zutil.c"
      sed -i '' 's/^#      ifndef fdopen$/#      if 0 \/* patched: collides with macOS SDK fdopen declaration *\//' \
        "$SRC/$name/custom/dependencies/libzlib/zutil.h"
      echo "=== [$name] patch GLideN64 BufferedDrawer barycoords（macOS core profile 黑屏；上游 PR #664）"
      python3 - "$SRC/$name/GLideN64/src/Graphics/OpenGLContext/opengl_BufferedDrawer.cpp" <<'PATCHEOF'
import io, sys
p = sys.argv[1]
s = io.open(p, encoding="utf-8", newline="").read()
old = "\tm_cachedAttribArray->enableVertexAttribArray(rectAttrib::barycoords, true);\n"
if old in s and "if (_glinfo.coverage) {\n\t\tm_cachedAttribArray->enableVertexAttribArray(rectAttrib::barycoords, true);" not in s:
    s = s.replace(old, "", 1)
    old2 = "\tif (_glinfo.coverage)\n"
    i = s.find(old2)
    if i >= 0:
        j = s.find("\n", i + len(old2))
        line = s[i + len(old2):j]
        s = s[:i] + "\tif (_glinfo.coverage) {\n\t\tm_cachedAttribArray->enableVertexAttribArray(rectAttrib::barycoords, true);\n" + line + "\n\t}\n" + s[j + 1:]
    io.open(p, "w", encoding="utf-8", newline="").write(s)
PATCHEOF
      echo "=== [$name] build (make)"
      (cd "$SRC/$name" && make -j"$JOBS" platform=osx ARCH=arm64) ;;
    parallel-dc)
      echo "=== [$name] build (make, arch=arm → Apple silicon)"
      (cd "$SRC/$name" && make -j"$JOBS" platform=osx arch=arm) ;;
    picodrive)
      echo "=== [$name] submodules (libpicofe/cyclone/libchdr)"
      (cd "$SRC/$name" && git submodule update --init --depth 1)
      echo "=== [$name] build (make -f Makefile.libretro)"
      (cd "$SRC/$name" && make -f Makefile.libretro -j"$JOBS" platform=osx ARCHFLAGS="-arch arm64") ;;
    dolphin)
      echo "=== [$name] submodules（Dolphin 外部依赖，首次很慢）"
      (cd "$SRC/$name" && git submodule update --init --depth 1)
      echo "=== [$name] build (cmake LIBRETRO=ON；Dolphin 体量大，耗时/占盘都很高)"
      cmake -S "$SRC/$name" -B "$SRC/$name/build-libretro" \
        -DLIBRETRO=ON -DENABLE_QT=OFF -DENABLE_NOGUI=OFF -DENABLE_TESTS=OFF \
        -DENABLE_AUTOUPDATE=OFF -DENABLE_ANALYTICS=OFF -DENABLE_LLVM=OFF \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 >/dev/null \
        && cmake --build "$SRC/$name/build-libretro" -j"$JOBS" ;;
    pcsx2)
      echo "=== [$name] submodules（PCSX2 外部依赖，首次较慢）"
      (cd "$SRC/$name" && git submodule update --init --depth 1)
      echo "=== [$name] build (cmake LIBRETRO=ON；体量与 Dolphin 同级)"
      cmake -S "$SRC/$name" -B "$SRC/$name/build-libretro" \
        -DLIBRETRO=ON -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 \
        -DCMAKE_DISABLE_FIND_PACKAGE_Qt5=TRUE >/dev/null \
        && cmake --build "$SRC/$name/build-libretro" -j"$JOBS" ;;
    ruffle)
      echo "=== [$name] patch wgpu-core vulkan feature（wgpu 0.16 未启用 Vulkan HalApi）"
      (cd "$SRC/$name" && git apply "$ROOT/prototype/scripts/ruffle-libretro-wgpu-core-vulkan.patch")
      echo "=== [$name] patch navigator（fetch/loadXML 的 async executor 驱动）"
      (cd "$SRC/$name" && git apply "$ROOT/prototype/scripts/ruffle-libretro-navigator.patch")
      (cd "$SRC/$name" && git apply "$ROOT/prototype/scripts/ruffle-libretro-audio.patch")
      echo "=== [$name] build (cargo build --release，需 Rust 工具链)"
      (cd "$SRC/$name" && cargo build --release)
      echo "=== [$name] fix Mach-O LINKEDIT string pool alignment（macOS 27 ld bug）+ re-sign"
      python3 "$ROOT/prototype/scripts/fix-macho-string-align.py" "$SRC/$name/target/release/libruffle_libretro.dylib"
      codesign -f -s - "$SRC/$name/target/release/libruffle_libretro.dylib"
      # cargo 产物名带 lib 前缀，统一改名后再由通用拷出逻辑拾取
      mkdir -p "$SRC/$name/dist"
      cp "$SRC/$name/target/release/libruffle_libretro.dylib" "$SRC/$name/dist/ruffle_libretro.dylib" ;;
    freej2me)
      echo "=== [$name] patch macOS 平台分支（#ifdef __linux__ → 兼容 __APPLE__）"
      (cd "$SRC/$name" && git apply "$ROOT/prototype/scripts/freej2me-macos.patch")
      echo "=== [$name] patch JDK9+ 类加载兼容 + 中文路径 UTF-8 还原"
      (cd "$SRC/$name" && git apply "$ROOT/prototype/scripts/freej2me-jdk9-compat.patch")
      echo "=== [$name] patch 隐藏 java 子进程的 Dock 图标（-Dapple.awt.UIElement=true）"
      (cd "$SRC/$name" && git apply "$ROOT/prototype/scripts/freej2me-hide-dock.patch")
      echo "=== [$name] build dylib (make -C src/libretro)"
      (cd "$SRC/$name/src/libretro" && make platform=osx ARCH=arm64 -j"$JOBS")
      echo "=== [$name] build jar (ant；必须用 JDK 11 口径编译，class 55 才能跑在 11 运行时)"
      echo "        用法：JAVA_HOME=<jdk11> PATH=<jdk11>/bin:\$PATH ant"
      (cd "$SRC/$name" && ant)
      echo "=== [$name] 提示：请把 $SRC/$name/build/freej2me-lr.jar 复制到 BIOS（system）目录，"
      echo "        并把 JDK 11 打包为 <system>/freej2me_system/jre.tar.gz 供 bundled_jre 自动解压"
      ;;
  esac || { echo "=== [$name] FAILED: build error" >&2; FAILED+=("$name(build)"); continue; }

  found="$(find "$SRC/$name" -name "$dylib" -not -path "*/.git/*" 2>/dev/null | head -1)"
  if [ -n "$found" ]; then
    cp "$found" "$OUT/$dylib"
    # 重编的 dylib 在 Apple silicon 上必须有效（ad-hoc）签名，否则 dlopen 时
    # 被 dyld 以 SIGKILL (Code Signature Invalid) 拒绝（2026-12-23 mupen 实测）。
    codesign -f -s - "$OUT/$dylib" >/dev/null 2>&1 || true
    echo "=== [$name] OK -> $OUT/$dylib"
  else
    echo "=== [$name] FAILED: built but $dylib not found" >&2
    FAILED+=("$name(locate)")
  fi
done

if [ ${#FAILED[@]} -gt 0 ]; then
  echo "FAILURES: ${FAILED[*]}" >&2
  exit 1
fi
echo "ALL CORES BUILT"
