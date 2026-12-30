#!/usr/bin/env bash
set -euo pipefail

# 构建 RetroBox Linux x86_64 Release 二进制与自包含 AppDir（target/RetroBox.AppDir）。

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
WORKSPACE="$(cd "$SCRIPT_DIR/../.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-$WORKSPACE/target}"
APPDIR="$TARGET_DIR/RetroBox.AppDir"
CORE_REPO=""
if [[ -n "${RETROBOX_CORE_DIR:-}" ]]; then
  CORE_REPO="$(cd "${RETROBOX_CORE_DIR}" && pwd)"
elif [[ -d "$WORKSPACE/../RetroBoxCore" ]]; then
  CORE_REPO="$(cd "$WORKSPACE/../RetroBoxCore" && pwd)"
fi
if [[ -n "$CORE_REPO" && ( -n "${RETROBOX_CORE_DIR:-}" || -d "$CORE_REPO/dist/linux-x86_64" ) ]]; then
  CORES_SRC="$CORE_REPO/dist/linux-x86_64"
  CORE_SCRIPTS="$CORE_REPO/scripts"
else
  CORES_SRC="$WORKSPACE/platforms/linux-x86_64"
  CORE_SCRIPTS="$SCRIPT_DIR"
fi
if [[ -n "$CORE_REPO" && -d "$CORE_REPO/assets/freebios" ]]; then
  FREEBIOS="$CORE_REPO/assets/freebios"
else
  FREEBIOS="$WORKSPACE/platforms/macos/freebios"
fi
ALLOW_PARTIAL_CORES="${ALLOW_PARTIAL_CORES:-0}"

cd "$WORKSPACE"
if [[ "$ALLOW_PARTIAL_CORES" != 1 ]]; then
  if [[ "${RETROBOX_CORE_RELEASE:-0}" == 1 ]]; then
    python3 "$WORKSPACE/prototype/scripts/core_release.py" --verify linux "$CORES_SRC"
  else
    bash "$CORE_SCRIPTS/build-fceumm.sh" linux "$CORES_SRC" "$CORES_SRC/licenses" --verify
  fi
fi
cargo build --release -p retrobox-app --bin retrobox

rm -rf "$APPDIR"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/lib/retrobox/cores" \
  "$APPDIR/usr/share/retrobox/bios" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/metainfo" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/licenses/retrobox"

BIN="$TARGET_DIR/release/retrobox"
cp -f "$BIN" "$APPDIR/usr/bin/retrobox"
chmod 755 "$APPDIR/usr/bin/retrobox"

# 导出 PNG 图标（供桌面入口与 AppImage 使用）
ICON_256="$APPDIR/usr/share/icons/hicolor/256x256/apps/retrobox.png"
"$BIN" --export-icon-png "$ICON_256"
cp -f "$ICON_256" "$APPDIR/retrobox.png"

cp -f "$WORKSPACE/platforms/linux/retrobox.desktop" "$APPDIR/usr/share/applications/retrobox.desktop"
cp -f "$WORKSPACE/platforms/linux/retrobox.desktop" "$APPDIR/retrobox.desktop"
cp -f "$WORKSPACE/platforms/linux/io.github.retrobox.RetroBox.metainfo.xml" \
  "$APPDIR/usr/share/metainfo/io.github.retrobox.RetroBox.metainfo.xml"
cp -f "$WORKSPACE/platforms/THIRD_PARTY.md" "$APPDIR/usr/share/licenses/retrobox/THIRD_PARTY.md"
[[ -f "$WORKSPACE/LICENSE" ]] && cp -f "$WORKSPACE/LICENSE" "$APPDIR/usr/share/licenses/retrobox/RetroBox-LICENSE"
if [[ -d "$CORES_SRC/licenses" ]]; then
  cp -R "$CORES_SRC/licenses/"* "$APPDIR/usr/share/licenses/retrobox/" 2>/dev/null || true
fi
cp -f "$FREEBIOS"/* "$APPDIR/usr/share/retrobox/bios/"

EXPECTED_CORES=(
  fceumm_libretro.so melonds_libretro.so gambatte_libretro.so mgba_libretro.so
  snes9x_libretro.so genesis_plus_gx_libretro.so mednafen_pce_libretro.so
  fbneo_libretro.so mame2003_plus_libretro.so pcsx_rearmed_libretro.so
  ppsspp_libretro.so stella2014_libretro.so mednafen_wswan_libretro.so
  mednafen_ngp_libretro.so mednafen_pcfx_libretro.so mednafen_saturn_libretro.so
  picodrive_libretro.so mupen64plus_next_libretro.so parallel_dc_libretro.so
  dolphin_libretro.so pcsx2_libretro.so citra_libretro.so
  ruffle_libretro.so freej2me_libretro.so
)

missing=0
for so in "${EXPECTED_CORES[@]}"; do
  if [[ -f "$CORES_SRC/$so" ]]; then
    cp -f "$CORES_SRC/$so" "$APPDIR/usr/lib/retrobox/cores/$so"
    chmod 755 "$APPDIR/usr/lib/retrobox/cores/$so"
  else
    missing=$((missing + 1))
    echo "  (missing optional core: $so)"
  fi
done

if [[ "$missing" -gt 0 && "$ALLOW_PARTIAL_CORES" != "1" ]]; then
  echo "ERROR: $missing Linux core(s) missing under $CORES_SRC. Run build-cores-linux.sh or set ALLOW_PARTIAL_CORES=1." >&2
  exit 1
fi

OPTIONAL_CORES=(
  vita3k_libretro.so
  cemu_libretro.so
)
for so in "${OPTIONAL_CORES[@]}"; do
  if [[ -f "$CORES_SRC/$so" ]]; then
    cp -f "$CORES_SRC/$so" "$APPDIR/usr/lib/retrobox/cores/$so"
    chmod 755 "$APPDIR/usr/lib/retrobox/cores/$so"
  fi
done

if [[ -f "$CORES_SRC/jre/bin/java" ]]; then
  cp -R "$CORES_SRC/jre" "$APPDIR/usr/lib/retrobox/jre"
  chmod +x "$APPDIR/usr/lib/retrobox/jre/bin/"* 2>/dev/null || true
  find "$APPDIR/usr/lib/retrobox/jre" -type f \( -name '*.so*' -o -name 'jspawnhelper' -o -name 'jexec' \) -exec chmod +x {} + 2>/dev/null || true
fi
if [[ -f "$CORES_SRC/freej2me-lr.jar" ]]; then
  cp -f "$CORES_SRC/freej2me-lr.jar" "$APPDIR/usr/share/retrobox/bios/freej2me-lr.jar"
fi
if [[ -d "$CORES_SRC/PPSSPP/assets" ]]; then
  mkdir -p "$APPDIR/usr/share/retrobox/bios/PPSSPP"
  cp -R "$CORES_SRC/PPSSPP/assets" "$APPDIR/usr/share/retrobox/bios/PPSSPP/assets"
fi

# 随包暂存系统 CJK 字体（不入 git 仓库，仅打包期从 build host 收集以兜底极简桌面环境中文显示）
FONT_OUT="$APPDIR/usr/share/fonts/retrobox"
mkdir -p "$FONT_OUT" "$APPDIR/usr/share/fontconfig"
if [[ -d /usr/share/fonts ]]; then
  while IFS= read -r fpath; do
    cp -f "$fpath" "$FONT_OUT/$(basename "$fpath")"
  done < <(find /usr/share/fonts -type f \( \
      -iname "NotoSansCJK*.ttc" -o -iname "NotoSansCJKSC*.otf" -o \
      -iname "NotoSansSC*.ttf" -o -iname "wqy-microhei.ttc" \
    \) 2>/dev/null | head -n 4)
fi
if compgen -G "$FONT_OUT/*" >/dev/null 2>&1; then
  cat > "$APPDIR/usr/share/fontconfig/fonts.conf" <<'FCONF'
<?xml version="1.0"?>
<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
<fontconfig>
  <include ignore_missing="yes">/etc/fonts/fonts.conf</include>
  <dir prefix="relative">../fonts/retrobox</dir>
</fontconfig>
FCONF
fi

if [[ -s "$CORES_SRC/runtime/libstdc++.so.6" ]]; then
  test -s "$CORES_SRC/licenses/libstdc++-copyright"
  install -Dm644 "$CORES_SRC/runtime/libstdc++.so.6" "$APPDIR/usr/lib/retrobox/runtime/libstdc++.so.6"
fi

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
export LD_LIBRARY_PATH="$HERE/usr/lib/retrobox/cores${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
if [[ -f "$HERE/usr/lib/retrobox/runtime/libstdc++.so.6" ]]; then
  export LD_LIBRARY_PATH="$HERE/usr/lib/retrobox/runtime:$LD_LIBRARY_PATH"
fi
if [[ -d "$HERE/usr/lib/retrobox/jre/bin" ]]; then
  export JAVA_HOME="$HERE/usr/lib/retrobox/jre"
  export PATH="$JAVA_HOME/bin:$PATH"
fi
if [[ -f "$HERE/usr/share/fontconfig/fonts.conf" ]]; then
  export FONTCONFIG_FILE="$HERE/usr/share/fontconfig/fonts.conf"
fi
exec "$HERE/usr/bin/retrobox" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

"$SCRIPT_DIR/sweep-target.sh" || true
echo "Built $APPDIR (missing cores: $missing)"
