#!/bin/bash
# 构建 3DS 实验路径（Vulkan / MoltenVK）的补丁版 Citra libretro（macOS arm64）。
# 上游 libretro/citra 固定在 ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3，补丁见
# 同目录 citra-libretro-macos-vulkan.patch 与 citra-libretro-queue.patch（3DS macOS 转译方案 v1.0）。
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
# 补丁可重复应用：正应用失败时，若已反向可应用视为已打过。
for name in citra-libretro-macos-vulkan citra-libretro-queue; do
  patch="$ROOT/prototype/scripts/$name.patch"
  if git apply --reverse --check "$patch" >/dev/null 2>&1; then
    echo "=== citra: $name already applied"
  else
    git apply "$patch"
  fi
done
cmake -G Ninja -S . -B build-macos \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DENABLE_LIBRETRO=ON -DENABLE_QT=OFF -DENABLE_SDL2=OFF -DENABLE_WEB_SERVICE=OFF \
  -DENABLE_SCRIPTING=OFF -DENABLE_OPENAL=OFF -DENABLE_LIBUSB=OFF -DENABLE_CUBEB=OFF \
  -DENABLE_TESTS=OFF -DENABLE_OPT=OFF -DUSE_SYSTEM_MOLTENVK=ON -DCMAKE_PREFIX_PATH=/opt/homebrew
ninja -C build-macos -j "$(sysctl -n hw.ncpu 2>/dev/null || echo 4)" citra_libretro
cp build-macos/citra_libretro.dylib "$OUT/citra_libretro.dylib"
install_name_tool -change /opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib \
  @loader_path/libMoltenVK.dylib "$OUT/citra_libretro.dylib" || true
codesign -f -s - "$OUT/citra_libretro.dylib"
echo "=== citra OK -> $OUT/citra_libretro.dylib"
