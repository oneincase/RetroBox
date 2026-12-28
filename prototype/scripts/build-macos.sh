#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"          # prototype/
WORKSPACE="$(cd "$ROOT/.." && pwd)"               # 仓库根（workspace target 所在）
VERSION="${VERSION:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$WORKSPACE/crates/retrobox-app/Cargo.toml" | head -n 1)}"
export RETROBOX_RELEASE_VERSION="${VERSION:?missing app version}"
cd "$WORKSPACE"
if [[ "${1:-}" == "--debug" ]]; then
  cargo build -p retrobox-app --bin retrobox
  profile=debug
else
  cargo build --release -p retrobox-app --bin retrobox
  profile=release
fi
APP="$WORKSPACE/target/RetroBox.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$WORKSPACE/target/$profile/retrobox" "$APP/Contents/MacOS/retrobox"
cp "$WORKSPACE/platforms/macos/Info.plist" "$APP/Contents/Info.plist"
if [[ -x /usr/libexec/PlistBuddy ]]; then
  /usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString ${VERSION%%-*}" "$APP/Contents/Info.plist"
fi
cp "$WORKSPACE/platforms/macos/RetroBox.entitlements" "$APP/Contents/Resources/RetroBox.entitlements"
ICON_TMP="$WORKSPACE/target/retrobox-icon-gen"
rm -rf "$ICON_TMP"
mkdir -p "$ICON_TMP/RetroBox.iconset"
"$WORKSPACE/target/$profile/retrobox" --export-icon-png "$ICON_TMP/icon_1024.png"
for sz in 16 32 128 256 512; do
  sips -z "$sz" "$sz" "$ICON_TMP/icon_1024.png" --out "$ICON_TMP/RetroBox.iconset/icon_${sz}x${sz}.png" >/dev/null
  sz2=$((sz * 2))
  sips -z "$sz2" "$sz2" "$ICON_TMP/icon_1024.png" --out "$ICON_TMP/RetroBox.iconset/icon_${sz}x${sz}@2x.png" >/dev/null
done
iconutil -c icns "$ICON_TMP/RetroBox.iconset" -o "$APP/Contents/Resources/RetroBox.icns"
rm -rf "$ICON_TMP"
# 打包全部平台核心：默认取 platforms/macos/ 下的预编译 dylib，可用 RETROBOX_<P>_CORE_SOURCE 覆盖。
# 核心由 prototype/scripts/build-cores.sh 从上游源码编译（见 platforms/macos/THIRD_PARTY.md 许可证清单）。
CORES=(
  "NES:fceumm_libretro.dylib"
  "NDS:melonds_libretro.dylib"
  "GB:gambatte_libretro.dylib"
  "GBA:mgba_libretro.dylib"
  "SNES:snes9x_libretro.dylib"
  "MD:genesis_plus_gx_libretro.dylib"
  "PCE:mednafen_pce_libretro.dylib"
  "ARCADE:fbneo_libretro.dylib"
  "ARCADE:mame2003_plus_libretro.dylib"
  # PS1/PSP 与 v0.5.8 新平台（SMS/GG/Sega CD 复用 genesis_plus_gx，不另加）
  "PS1:pcsx_rearmed_libretro.dylib"
  "PSP:ppsspp_libretro.dylib"
  "ATARI2600:stella2014_libretro.dylib"
  "WONDERSWAN:mednafen_wswan_libretro.dylib"
  "NGP:mednafen_ngp_libretro.dylib"
  "PCFX:mednafen_pcfx_libretro.dylib"
  "32X:picodrive_libretro.dylib"
  "SATURN:mednafen_saturn_libretro.dylib"
  "DREAMCAST:parallel_dc_libretro.dylib"
  "N64:mupen64plus_next_libretro.dylib"
  "GC:dolphin_libretro.dylib"
  "PS2:pcsx2_libretro.dylib"
  "3DS:citra_libretro.dylib"
  "PSV:vita3k_libretro.dylib"
  "WIIU:cemu_libretro.dylib"
  "FLASH:ruffle_libretro.dylib"
  "JAVA:freej2me_libretro.dylib"
)
STRICT_CORES="${STRICT_CORES:-0}"
if [[ "$STRICT_CORES" == 1 ]]; then
  bash "$ROOT/scripts/build-fceumm.sh" macos "$WORKSPACE/platforms/macos" "$WORKSPACE/platforms/macos/licenses" --verify
  if [[ -n "${RETROBOX_NES_CORE_SOURCE:-}" ]]; then
    cmp "$RETROBOX_NES_CORE_SOURCE" "$WORKSPACE/platforms/macos/fceumm_libretro.dylib"
  fi
fi
missing_cores=0
for entry in "${CORES[@]}"; do
  platform="${entry%%:*}"
  dylib="${entry#*:}"
  override_var="RETROBOX_${platform}_CORE_SOURCE"
  source_path="${!override_var:-$WORKSPACE/platforms/macos/$dylib}"
  if [[ -f "$source_path" ]]; then
    cp "$source_path" "$APP/Contents/Resources/$dylib"
    chmod +x "$APP/Contents/Resources/$dylib"
  else
    missing_cores=$((missing_cores + 1))
    echo "Warning: no bundled $platform core at $source_path. Set $override_var to include one." >&2
  fi
done
if [[ "$missing_cores" -gt 0 && "$STRICT_CORES" == "1" ]]; then
  echo "ERROR: $missing_cores macOS core(s) missing while STRICT_CORES=1" >&2
  exit 1
fi
# PPSSPP and the frontend both look in Contents/Frameworks first; symlink in
# Resources shares the exact same binary with cores linked to @loader_path.
if [[ -f "$WORKSPACE/platforms/macos/libMoltenVK.dylib" ]]; then
  mkdir -p "$APP/Contents/Frameworks" "$APP/Contents/Resources"
  cp "$WORKSPACE/platforms/macos/libMoltenVK.dylib" "$APP/Contents/Frameworks/"
  ln -sf ../Frameworks/libMoltenVK.dylib "$APP/Contents/Resources/libMoltenVK.dylib"
  cp "$WORKSPACE/platforms/macos/MoltenVK-LICENSE" "$APP/Contents/Resources/"
fi
if [[ -f "$WORKSPACE/platforms/THIRD_PARTY.md" ]]; then
  mkdir -p "$APP/Contents/Resources/licenses"
  cp "$WORKSPACE/platforms/THIRD_PARTY.md" "$APP/Contents/Resources/THIRD_PARTY.md"
  cp "$WORKSPACE/platforms/THIRD_PARTY.md" "$APP/Contents/Resources/licenses/THIRD_PARTY.md"
fi
if [[ -f "$WORKSPACE/LICENSE" ]]; then
  mkdir -p "$APP/Contents/Resources/licenses"
  cp "$WORKSPACE/LICENSE" "$APP/Contents/Resources/licenses/RetroBox-LICENSE"
fi
if [[ -d "$WORKSPACE/platforms/macos/licenses" ]]; then
  mkdir -p "$APP/Contents/Resources/licenses"
  cp -R "$WORKSPACE/platforms/macos/licenses/"* "$APP/Contents/Resources/licenses/" 2>/dev/null || true
fi
if [[ -d "$WORKSPACE/platforms/macos/freebios" ]]; then
  mkdir -p "$APP/Contents/Resources/bios"
  cp "$WORKSPACE/platforms/macos/freebios/bios7.bin" "$APP/Contents/Resources/bios/bios7.bin"
  cp "$WORKSPACE/platforms/macos/freebios/bios9.bin" "$APP/Contents/Resources/bios/bios9.bin"
  cp "$WORKSPACE/platforms/macos/freebios/README.txt" "$APP/Contents/Resources/bios/README.txt"
fi
if [[ -f "$WORKSPACE/platforms/macos/jre/bin/java" ]]; then
  rm -rf "$APP/Contents/Resources/jre"
  cp -R "$WORKSPACE/platforms/macos/jre" "$APP/Contents/Resources/jre"
  chmod +x "$APP/Contents/Resources/jre/bin/"* 2>/dev/null || true
  find "$APP/Contents/Resources/jre" -type f \( -name '*.dylib' -o -name 'jspawnhelper' -o -name 'jexec' \) -exec chmod +x {} + 2>/dev/null || true
fi
if [[ -f "$WORKSPACE/platforms/macos/freej2me-lr.jar" ]]; then
  mkdir -p "$APP/Contents/Resources/bios"
  cp "$WORKSPACE/platforms/macos/freej2me-lr.jar" "$APP/Contents/Resources/bios/freej2me-lr.jar"
fi
if [[ -d "$WORKSPACE/platforms/macos/PPSSPP/assets" ]]; then
  mkdir -p "$APP/Contents/Resources/bios/PPSSPP"
  rm -rf "$APP/Contents/Resources/bios/PPSSPP/assets"
  cp -R "$WORKSPACE/platforms/macos/PPSSPP/assets" "$APP/Contents/Resources/bios/PPSSPP/assets"
fi
chmod +x "$APP/Contents/MacOS/retrobox"
if [[ -n "${APPLE_SIGNING_IDENTITY:-}" ]]; then
  codesign --force --deep --options runtime --timestamp \
    --entitlements "$APP/Contents/Resources/RetroBox.entitlements" \
    --sign "$APPLE_SIGNING_IDENTITY" "$APP"
else
  codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
fi
touch "$APP"
"$ROOT/scripts/sweep-target.sh" || true
echo "Built $APP"
