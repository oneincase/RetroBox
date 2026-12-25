#!/bin/bash
# 构建 3DS 实验路径（Vulkan / MoltenVK）的补丁版 Citra libretro（macOS arm64）。
# 上游 libretro/citra 固定在 ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3，补丁见
# 同目录 citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds}.patch
# （macOS 转译方案 v1.0 + 存档恢复延迟重建修复 v0.5.50 + VulkanWorker
# device lost 异常捕获 v0.5.75 + D16→RG8 转换/device lost 优雅返回 v0.5.77
# + 软件着色器路径缓存页计数断言容错 v0.5.78
# + 同进程重载 3DS 游戏复位设备状态 v0.5.79）。
# 产物 platforms/macos/citra_libretro.dylib（@loader_path/libMoltenVK.dylib + ad-hoc 签名）。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SRC="$ROOT/cores-src/citra-libretro"
OUT="$ROOT/platforms/macos"

if [ ! -d "$SRC/.git" ]; then
  git clone --depth 1 https://github.com/libretro/citra.git "$SRC"
  (cd "$SRC" && git fetch --depth 1 origin ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3 \
              && git checkout -q ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3)
fi
cd "$SRC"
git submodule update --init --recursive --depth 1
# 最后的验证修复会改写首个补丁的 present 提交代码，因此先检查末层。
patch_dir="$ROOT/prototype/scripts"
if git apply --reverse --check "$patch_dir/citra-libretro-reload3ds.patch" >/dev/null 2>&1; then
  echo "=== citra: Vulkan patches already applied"
else
  for name in macos-vulkan queue validation savestate devicelost d16rg8 swshaders reload3ds; do
    patch="$patch_dir/citra-libretro-$name.patch"
    if git apply --reverse --check "$patch" >/dev/null 2>&1; then
      echo "=== citra: $name already applied"
    else
      git apply "$patch"
    fi
  done
fi
cmake -G Ninja -S . -B build-macos \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DENABLE_LIBRETRO=ON -DENABLE_QT=OFF -DENABLE_SDL2=OFF -DENABLE_WEB_SERVICE=OFF \
  -DENABLE_SCRIPTING=OFF -DENABLE_OPENAL=OFF -DENABLE_LIBUSB=OFF -DENABLE_CUBEB=OFF \
  -DENABLE_TESTS=OFF -DENABLE_OPT=OFF -DUSE_SYSTEM_MOLTENVK=ON -DCMAKE_PREFIX_PATH=/opt/homebrew
ninja -C build-macos -j "$(sysctl -n hw.ncpu 2>/dev/null || echo 4)" citra_libretro
candidate="$(mktemp "$OUT/.citra_libretro.XXXXXX")"
trap 'rm -f "$candidate"' EXIT
cp -p build-macos/citra_libretro.dylib "$candidate"
install_name_tool -change /opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib \
  @loader_path/libMoltenVK.dylib "$candidate"
strip -x "$candidate" >/dev/null 2>&1 || true
codesign -f -s - "$candidate"
mv -f "$candidate" "$OUT/citra_libretro.dylib"
echo "=== citra OK -> $OUT/citra_libretro.dylib"
