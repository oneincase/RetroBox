# RetroBox Bundled Cores & Third-Party Material

## FCEUmm on desktop and Android

All four build targets use the libretro-fceumm revision listed below (GPL-2.0). The distribution includes `licenses/fceumm/source.tgz`, `Copying`, `Authors`, `build.txt` and the shared `build-fceumm.sh` recipe. Desktop bundles also include the state probe source and a checksum of the core before packaging. The probe generates a test cartridge at runtime. No game files are distributed.

## Android ARM64

The Android APK and App Bundle (`arm64-v8a`) bundle 14 pinned-commit Libretro cores covering 16 platforms, built cleanly with NDK 30 (`30.0.16248370`) and 16 KiB LOAD alignment:
- `fceumm` (`NES / FDS`, GPL-2.0, `e13f3b02101e8e2a73633dd4f86c5a2ee2def8df`)
- `gambatte` (`GB / GBC`, GPL-2.0, `5ab5012179b54dd2f8c142f324d3e714c98cecac`)
- `mgba` (`GBA`, MPL-2.0, `0756cfb071bf1031b60777cfa02efa360a015c32`)
- `snes9x` (`SNES`, Snes9x Custom non-commercial, `af870e0e46e02c64818d02db221040cc06d4aafc`)
- `genesis_plus_gx` (`Mega Drive / Master System / Game Gear`, Custom non-commercial, `5d0164bc3f6795c84bc1f0035554743d14604acc`)
- `mednafen_pce` (`PC Engine HuCard`, GPL-2.0, `5cafa6cdf071e5017e2399efb093b21ee1bb90a2`)
- `stella2014` (`Atari 2600`, GPL-2.0, `7d1361e407e63f29e52892655069e5fb4096e691`)
- `mednafen_wswan` (`WonderSwan / Color`, GPL-2.0, `77d26500ac23f7d30ecfd4014a9ce2bdcbe67963`)
- `mednafen_ngp` (`Neo Geo Pocket / Color`, GPL-2.0, `a50d5ac288a81f2104ddf43195a4efdd15c72227`)
- `fbneo` (`Arcade`, FBNeo Custom non-commercial, `a559778bdc4566fe6fa6c27947a320200faf7778`, built with `fbneo-neomahjong-dip-offset.patch`)
- `mupen64plus_next` (`N64`, GPL-2.0, `8623e490a8773fcb6c10f424cebbdb0ac44e88ea`)
- `pcsx_rearmed` (`PS1`, GPL-2.0-or-later / GPL-3.0, `e18c57469424764a191275868fa292da5899cb42`)
- `melonds` (`NDS`, GPL-3.0, `e67278ed388452bce6d41b54180d26065fd65e21`, with bundled clean-room BSD-2-Clause `assets/freebios/{bios7.bin,bios9.bin}`)
- `ppsspp` (`PSP`, GPL-2.0-or-later, `7b4ddb426bbe9e287bb7f19b0cfaebb4ea0d41d8`, with bundled open `assets/PPSSPP/assets` and `SUBMODULES.txt`)

Both Debug APK and Release APK/AAB package `assets/licenses/RetroBox-LICENSE`, `assets/licenses/THIRD_PARTY.md`, `assets/licenses/PRIVACY.md`, `assets/licenses/NES_CORE.md`, `assets/licenses/CORES.md`, `assets/licenses/freebios-README.txt`, `assets/licenses/build-android.sh`, `assets/licenses/build-cores-android.sh`, and per-core directories under `assets/licenses/<core>/` (upstream license text, patches where applied, build script, and reproducible `source.tgz` matching the compiled core sources). See [Android build instructions](./android/README.md) and [Android privacy/compatibility notes](./android/PRIVACY.md). No game ROM or commercial BIOS is shipped (`freebios` is clean-room BSD-2-Clause NDS helper code). The full platform matrix below describes desktop targets.

RetroBox is licensed under GPL-3.0-only and distributed for non-commercial use. No game ROMs or commercial BIOS files are included; users must supply legally obtained ROM files and required proprietary console BIOS images.

For full macOS historical build notes see [`platforms/macos/THIRD_PARTY.md`](./macos/THIRD_PARTY.md).

## Runtime & Platform Dependencies

- Linux AppDir includes the Jammy GCC libstdc++ runtime (GPL with GCC Runtime Library Exception). See `usr/share/licenses/retrobox/libstdc++-copyright` and `libstdc++-version` for the package notices and version. Source packages are available from the [Ubuntu Toolchain archive](https://launchpad.net/~ubuntu-toolchain-r/+archive/ubuntu/test).

- **Vulkan**:
  - **macOS**: `libMoltenVK.dylib` (KhronosGroup/MoltenVK, Apache-2.0; license text bundled as `MoltenVK-LICENSE`).
  - **Windows / Linux**: Dynamically loads system `vulkan-1.dll` / `libvulkan.so.1` ICD drivers without redistribution of proprietary GPU vendor DLLs.
- **FreeJ2ME Runtime (`jlink` Trimmed JRE)**:
  - Bundled under `jre/` (`java` + `java.desktop` + `java.logging` + `java.naming`) built from Eclipse Temurin OpenJDK (GPL-2.0 with Classpath Exception). Source and upstream notices available via Eclipse Adoptium (`adoptium.net`).
- **UI & Rust Workspace Crates**:
  - Slint (GPLv3), wgpu / ash / cpal / gilrs / ring / argon2 / chacha20poly1305 / reqwest / serde / zip / tar / semver / rfd (respective OSI licenses).

## Bundled Libretro Cores (All 28 Platforms)

| Core | Platform | Upstream | License | Notes |
|---|---|---|---|---|
| fceumm | NES / FDS | libretro-fceumm | GPL-2.0 | Source offer compliant |
| melonDS | NDS | libretro-melonds | GPL-3.0 | Runs isolated via `--retrobox-core-worker` |
| Gambatte | GB / GBC | libretro/Gambatte-libretro | GPL-2.0 | Source offer compliant |
| mGBA | GBA | libretro/mgba | MPL-2.0 | Source offer compliant |
| Snes9x | SNES | libretro/snes9x | Snes9x Custom (non-commercial) | Allowed under RetroBox non-commercial positioning |
| Genesis Plus GX | MD / SMS / GG / Sega CD | libretro/Genesis-Plus-GX | Custom (non-commercial) | Allowed under RetroBox non-commercial positioning |
| Beetle PCE | PC Engine | libretro/beetle-pce-libretro | GPL-2.0 | Source offer compliant |
| FBNeo | Arcade | libretro/FBNeo | FBNeo Custom (non-commercial) | Built with `fbneo-neomahjong-dip-offset.patch` |
| MAME 2003-Plus | Arcade (Alt) | libretro/mame2003-plus-libretro | MAME 2003-Plus Custom (non-commercial) | Allowed under non-commercial positioning |
| PCSX-ReARMed | PS1 | libretro/pcsx_rearmed | GPL-3.0 | Source offer compliant |
| PPSSPP | PSP | libretro/ppsspp | GPL-2.0-or-later | Ships required open `PPSSPP/assets` |
| Citra (fork) | 3DS | libretro/citra @ `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3` | GPL-2.0+ | Patched with `citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds,resscale,hwasync,syncpresent}.patch` in [`prototype/scripts/`](../prototype/scripts/); source offer via upstream commit + repo patch series |
| Beetle WonderSwan | WonderSwan / Color | libretro/beetle-wswan-libretro | GPL-2.0 | Source offer compliant |
| Beetle NeoPop | Neo Geo Pocket / Color | libretro/beetle-ngp-libretro | GPL-2.0 | Source offer compliant |
| Beetle PC-FX | PC-FX | libretro/beetle-pcfx-libretro | GPL-2.0 | Requires user PC-FX BIOS |
| Beetle Saturn | Sega Saturn | libretro/beetle-saturn-libretro | GPL-2.0 | Requires user Saturn BIOS |
| Stella 2014 | Atari 2600 | libretro/stella2014-libretro | GPL-2.0 | Source offer compliant |
| Mupen64Plus-Next | N64 | libretro/mupen64plus-libretro-nx | GPL-2.0 | Runs on headless CGL/WGL/EGL OpenGL frontend |
| ParaLLEl DC | Dreamcast | libretro/parallel-dc | GPL-2.0 | Requires user Dreamcast BIOS |
| PicoDrive | Sega 32X | libretro/picodrive | Custom (non-commercial) | Non-commercial redistribution permitted |
| Dolphin | GameCube | libretro/dolphin | GPL-2.0-or-later | Headless Vulkan/GL negotiated |
| PCSX2 | PS2 | libretro/pcsx2 | GPL-3.0 | Requires user-dumped PS2 BIOS |
| Vita3K (libretro) | PS Vita | WizzardSK/vita3k-libretro (`libretro`) | GPL-2.0-or-later | Built with `BUILD_VITA3K=1`; requires user `vita3k/firmware.pup` + `preinst.pup` |
| ParaLLEl GX2 (Cemu) | Wii U | libretro/parallel-gx2 (`libretro`) | MPL-2.0 | Built with `BUILD_CEMU=1`; staged as `cemu_libretro` (fallback `parallel_gx2_libretro`); macOS carries `cemu-libretro-{01-metal-headless,02-metal-backend}.patch`; `.wud`/`.wux`/`.iso` need `*.key` or `Cemu/keys.txt` |
| Ruffle (libretro) | Flash (SWF) | JesseTG/ruffle_libretro | MIT OR Apache-2.0 | Built with `ruffle-libretro-wgpu-core-vulkan.patch` |
| FreeJ2ME | J2ME | hex007/freej2me | GPL-3.0 | Uses `freej2me-hide-dock.patch` (`__APPLE__` guarded) + bundled Temurin `jlink` JRE |

## Bundled Open-Source Firmware & Release License Archive

- `freebios/bios7.bin`, `freebios/bios9.bin`, `freebios/firmware.bin`: Clean-room NDS firmware replacement by Gilead Kutnick (BSD-2-Clause, `freebios/README.txt`).
- **Release License Collection (`LEGAL-001`)**: `build-cores-{macos,windows,linux}.{sh,ps1}` collect upstream core license files, `RetroBox-LICENSE`, `THIRD_PARTY.md`, `MoltenVK-LICENSE`, `freebios-README.txt`, and `CORES-PROVENANCE.txt` into `licenses/`, which `build-{macos.sh,windows.ps1,linux.sh}` bundle into `Contents/Resources/licenses/` (macOS), `licenses/` (Windows), and `usr/share/licenses/retrobox/` (Linux).
