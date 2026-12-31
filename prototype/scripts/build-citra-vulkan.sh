#!/bin/bash
# 构建 3DS 实验路径（Vulkan / MoltenVK）的补丁版 Citra libretro（macOS arm64）。
# 上游 libretro/citra 固定在 ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3，补丁见
# 同目录 citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds,resscale,hwasync,syncpresent}.patch
# （macOS 转译方案 v1.0 + 存档恢复延迟重建修复 v0.5.50 + VulkanWorker
# device lost 异常捕获 v0.5.75 + D16→RG8 转换/device lost 优雅返回 v0.5.77
# + 软件着色器路径缓存页计数断言容错 v0.5.78
# + 同进程重载 3DS 游戏复位设备状态 v0.5.79）。
# 产物 platforms/macos/citra_libretro.dylib（@loader_path/libMoltenVK.dylib + ad-hoc 签名）。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
if [[ "${RETROBOX_FORCE_LOCAL_CORES:-0}" != "1" ]]; then
  _core_repo="${RETROBOX_CORE_DIR:-$(cd "$ROOT/.." && pwd)/RetroBoxCore}"
  if [[ -f "$_core_repo/scripts/build-citra-vulkan.sh" ]]; then
    exec bash "$_core_repo/scripts/build-citra-vulkan.sh" "$@"
  fi
fi
SRC="$ROOT/cores-src/citra-libretro"
OUT="$ROOT/platforms/macos"
CLEAN_CORE_BUILD_DIRS="${CLEAN_CORE_BUILD_DIRS:-0}"
REV="ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3"

git_retry() {
  local attempt=1
  local max_attempts=4
  while true; do
    if "$@"; then
      return 0
    fi
    if [[ "$attempt" -ge "$max_attempts" ]]; then
      echo "ERROR: git command failed after $max_attempts attempts: $*" >&2
      return 1
    fi
    echo "WARN: git command failed (attempt $attempt/$max_attempts), retrying in $((attempt * 5))s..." >&2
    sleep $((attempt * 5))
    attempt=$((attempt + 1))
  done
}

if [ ! -d "$SRC/.git" ]; then
  rm -rf "$SRC"
  git_retry git clone --no-checkout --depth 1 https://github.com/libretro/citra.git "$SRC"
fi
cd "$SRC"
git_retry git fetch --depth 1 origin "$REV"
git checkout -qf "$REV"
git submodule sync --recursive
git_retry git submodule update --init --recursive --depth=1 || git_retry git submodule update --init --recursive
# 最后的验证修复会改写首个补丁的 present 提交代码，因此先检查末层。
patch_dir="$ROOT/prototype/scripts"
if git apply --reverse --check "$patch_dir/citra-libretro-syncpresent.patch" >/dev/null 2>&1; then
  echo "=== citra: Vulkan patches already applied"
else
  for name in macos-vulkan queue validation savestate devicelost d16rg8 swshaders reload3ds resscale hwasync syncpresent; do
    patch="$patch_dir/citra-libretro-$name.patch"
    if git apply --reverse --check "$patch" >/dev/null 2>&1; then
      echo "=== citra: $name already applied"
    else
      git apply "$patch"
    fi
  done
fi
if ! command -v glslang >/dev/null 2>&1 && ! command -v glslangValidator >/dev/null 2>&1; then
  echo "ERROR: glslang (or glslangValidator) not found; install via 'brew install glslang' so patched Vulkan shaders compile." >&2
  exit 1
fi
MVK_PREFIX="$(brew --prefix molten-vk 2>/dev/null || echo /opt/homebrew/opt/molten-vk)"
cmake -G Ninja -S . -B build-macos \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 \
  -DENABLE_LIBRETRO=ON -DENABLE_QT=OFF -DENABLE_SDL2=OFF -DENABLE_WEB_SERVICE=OFF \
  -DENABLE_SCRIPTING=OFF -DENABLE_OPENAL=OFF -DENABLE_LIBUSB=OFF -DENABLE_CUBEB=OFF \
  -DENABLE_TESTS=OFF -DENABLE_OPT=OFF -DUSE_SYSTEM_MOLTENVK=ON -DCMAKE_PREFIX_PATH="$MVK_PREFIX;/opt/homebrew"
ninja -C build-macos -j "$(sysctl -n hw.ncpu 2>/dev/null || echo 4)" citra_libretro
candidate="$(mktemp "$OUT/.citra_libretro.XXXXXX")"
trap 'rm -f "$candidate"' EXIT
cp -p build-macos/citra_libretro.dylib "$candidate"
for old_mvk in \
  "$MVK_PREFIX/lib/libMoltenVK.dylib" \
  "/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib" \
  "/opt/homebrew/lib/libMoltenVK.dylib" \
  "/usr/local/opt/molten-vk/lib/libMoltenVK.dylib"
do
  install_name_tool -change "$old_mvk" @loader_path/libMoltenVK.dylib "$candidate" 2>/dev/null || true
done
strip -x "$candidate" >/dev/null 2>&1 || true
codesign -f -s - "$candidate"
mv -f "$candidate" "$OUT/citra_libretro.dylib"
if [[ "$CLEAN_CORE_BUILD_DIRS" == "1" ]]; then
  rm -rf "$SRC/build-macos"
fi
echo "=== citra OK -> $OUT/citra_libretro.dylib"
