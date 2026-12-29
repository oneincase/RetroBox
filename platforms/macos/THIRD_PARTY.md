# Bundled emulator cores and third-party material

Desktop LAN play now also uses the existing Snes9x, Genesis Plus GX (v1.7.4 51348f6), Beetle PCE, Stella 2014, FinalBurn Neo (b59dfea) and MAME 2003-Plus (457f5c7) cores alongside FCEUmm. The LAN dependency index contains driver identifiers, parent and BIOS relationships, and disk names exported from these two arcade builds. Players supply their own matching archives and disks locally. This change adds no core binaries or game files and leaves the distribution and license terms below unchanged.

FCEUmm uses the [same source pin](../THIRD_PARTY.md) on macOS, Linux, Windows and Android. The bundle includes the verified upstream source archive, license, authors, flags and build script under `licenses/fceumm/`.

Linux 专用 C++ 运行库见[跨平台许可清单](../THIRD_PARTY.md)，不随 macOS 应用分发。

RetroBox bundles third-party emulator cores and open-source runtime components built via `prototype/scripts/build-cores-macos.sh` / `build-cores.sh` / `build-citra-vulkan.sh` (see the cross-platform inventory in [`platforms/THIRD_PARTY.md`](../THIRD_PARTY.md)). The application never bundles game ROMs or proprietary commercial BIOS images; users supply legally obtained ROMs and required proprietary firmware.

## Vulkan runtime

When present, `libMoltenVK.dylib` is copied into `Contents/Frameworks` (symlinked in `Contents/Resources`) so the frontend, PCSX2, Citra, Dolphin, PPSSPP, Vita3K, Cemu (Vulkan fallback), and Ruffle share the exact same MoltenVK image. Local builds pin [KhronosGroup/MoltenVK](https://github.com/KhronosGroup/MoltenVK) (Apache-2.0) and include `Contents/Resources/MoltenVK-LICENSE` plus `Contents/Resources/licenses/`.

The macOS Citra Vulkan build uses libretro/citra at commit `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3`, applying all 8 RetroBox Vulkan/lifecycle patches (`citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds}.patch`) from [`prototype/scripts/`](../../prototype/scripts/). They enable headless swapchain readback, synchronize worker queue submissions, handle device-lost recovery, and clean reload state.

The macOS validation script uses [Khronos Vulkan Validation Layers](https://github.com/KhronosGroup/Vulkan-ValidationLayers) 1.4.357.0 (Apache-2.0) for development only. Its [Homebrew bottle checksums](https://github.com/Homebrew/homebrew-core/blob/fc06878461704657101ae7628312a7d40cb4f027/Formula/v/vulkan-validationlayers.rb) are pinned in the script. The app does not ship this layer.

## Cores

| Core | Platform | Upstream | License | License file | Distribution notes |
|---|---|---|---|---|---|
| fceumm | NES / FDS | libretro-fceumm | GPL-2.0 | `licenses/fceumm/Copying` | freely redistributable with source offer |
| melonDS | NDS | libretro-melonds | GPL-3.0 | upstream COPYING | freely redistributable |
| Gambatte | GB / GBC | libretro/Gambatte-libretro | GPL-2.0 | upstream COPYING | freely redistributable |
| mGBA | GBA | libretro/mgba | MPL-2.0 | upstream LICENSE | freely redistributable |
| Snes9x | SNES | libretro/snes9x | Snes9x custom license | upstream LICENSE | **non-commercial** — see LEGAL-001 |
| Genesis Plus GX | Mega Drive | libretro/Genesis-Plus-GX | custom (non-commercial) | upstream LICENSE.txt | **non-commercial** — see LEGAL-001 |
| Beetle PCE | PC Engine | libretro/beetle-pce-libretro | GPL-2.0 | upstream COPYING | freely redistributable |
| FBNeo | Arcade | libretro/FBNeo | FBNeo custom license (non-commercial) | upstream LICENSE.md → src/license.txt | non-commercial redistribution permitted; built with `prototype/scripts/fbneo-neomahjong-dip-offset.patch` |
| MAME 2003 Plus | Arcade (alt, zip-only) | libretro/mame2003-plus-libretro | MAME 2003-Plus custom license (non-commercial) | upstream LICENSE.md | non-commercial redistribution permitted |
| PCSX-ReARMed | PS1 | libretro/pcsx_rearmed | GPL-3.0 | upstream COPYING | freely redistributable |
| PPSSPP | PSP | libretro/ppsspp | GPL-2.0-or-later | upstream LICENSE | freely redistributable; core requires the separate PPSSPP `assets/` (fonts, ini) placed by the user under `PPSSPP/assets` in the BIOS directory |
| Citra (fork) | 3DS | libretro/citra (`ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3`) | GPL-2.0+ | `licenses/citra-libretro/` + `CORES-PROVENANCE.txt` | Built via `build-citra-vulkan.sh` with all 8 `citra-libretro-*.patch` patches; source offer via upstream commit + patch series |
| Beetle WonderSwan | WonderSwan / SwanCrystal | libretro/beetle-wswan-libretro | GPL-2.0 | upstream COPYING | freely redistributable |
| Beetle NeoPop | Neo Geo Pocket / Color | libretro/beetle-ngp-libretro | GPL-2.0 | upstream COPYING | freely redistributable |
| Beetle PC-FX | PC-FX | libretro/beetle-pcfx-libretro | GPL-2.0 | upstream COPYING | freely redistributable; needs `pcfx.rom` BIOS |
| Beetle Saturn | Sega Saturn | libretro/beetle-saturn-libretro | GPL-2.0 | upstream COPYING | freely redistributable; needs Saturn BIOS |
| Stella 2014 | Atari 2600 | libretro/stella2014-libretro | GPL-2.0 | stella/license.txt | freely redistributable |
| Mupen64Plus-Next | N64 | libretro/mupen64plus-libretro-nx | GPL-2.0 | upstream LICENSE | freely redistributable |
| ParaLLEl DC (Flycast fork) | Dreamcast | libretro/parallel-dc | GPL-2.0 | upstream LICENSE | freely redistributable; needs Dreamcast BIOS |
| PicoDrive | Sega 32X | libretro/picodrive | PicoDrive custom (non-commercial) | upstream COPYING | **non-commercial** redistribution only |
| Genesis Plus GX（同上，v0.5.8 起兼作 SMS / Game Gear / Sega CD 核心） | SMS / GG / Sega CD | libretro/Genesis-Plus-GX | custom (non-commercial) | upstream LICENSE.txt | **non-commercial** — see LEGAL-001 |
| Dolphin | GameCube (core also supports Wii) | libretro/dolphin | GPL-2.0-or-later | upstream COPYING | freely redistributable; obtained from libretro buildbot nightly osx/arm64 |
| PCSX2 | PS2 | libretro/pcsx2 | GPL-3.0 | upstream COPYING | freely redistributable; needs a user-dumped PS2 BIOS under `pcsx2/bios` in the system directory; macOS dylib currently obtained from libretro buildbot nightly osx/arm64 |
| Vita3K (libretro) | PS Vita | WizzardSK/vita3k-libretro (`libretro`) | GPL-2.0-or-later | `licenses/vita3k-libretro/` + `CORES-PROVENANCE.txt` | freely redistributable; built via `build-cores-macos.sh vita3k` with `vita3k-libretro-macos-texture-cache.patch` for Vulkan texture tracking on Apple Silicon; requires user `vita3k/firmware.pup` + `preinst.pup` |
| ParaLLEl GX2 (Cemu) | Wii U | libretro/parallel-gx2 (`libretro`) | MPL-2.0 | `licenses/parallel-gx2/` + `CORES-PROVENANCE.txt` | freely redistributable; staged as `cemu_libretro.dylib`; built via `build-cores-macos.sh cemu` with `cemu-libretro-{01-metal-headless,02-metal-backend}.patch` for macOS 15+ native Metal/`IOSurface`, `cemu-libretro-06-runtime-mods.patch` for per-game mods, `cemu-libretro-07-shader-warmup.patch` for cache progress and `cemu-libretro-08-macos-idle.patch` for bounded idle waits on Apple Silicon; `.wud`/`.wux`/`.iso` require `*.key` or `Cemu/keys.txt` |
| Ruffle (libretro port) | Flash (SWF) | JesseTG/ruffle_libretro (community port of ruffle-rs/Ruffle) | MIT OR Apache-2.0 (Ruffle upstream) | `licenses/ruffle/` + `CORES-PROVENANCE.txt` | Built from source with `ruffle-libretro-wgpu-core-vulkan.patch` + `ruffle-libretro-navigator.patch` + `ruffle-libretro-audio.patch` + Mach-O alignment fix; bundled in `Contents/Resources/` |
| FreeJ2ME | J2ME | hex007/freej2me | GPL-3.0 (with ObjectWeb ASM exception) | `licenses/freej2me/` + `CORES-PROVENANCE.txt` | Bundled with `freej2me-lr.jar` + trimmed Eclipse Temurin `jlink` JRE (`Contents/Resources/jre/`) and `freej2me-{macos,jdk9-compat,hide-dock}.patch` |

## License position (LEGAL-001 resolution)

RetroBox is GPL-3.0 licensed and stays non-commercial. The application source contains no emulator core code: cores are separate third-party components that users build from upstream (`scripts/build-cores.sh`) and load at runtime.

1. Snes9x, Genesis Plus GX, FBNeo and MAME 2003 Plus licenses permit non-commercial redistribution, which matches this project's positioning. A commercial release would require replacing those cores (e.g. bsnes, GPLv3, for SNES) or obtaining permission.
2. Each release must ship the full license text of every bundled core and record the upstream commit the binaries were built from.

## Bundled BIOS

`freebios/bios7.bin` and `freebios/bios9.bin` are the custom NDS ARM7/ARM9 BIOS replacement by Gilead Kutnick (BSD-2-Clause, not derived from Nintendo's BIOS). The full license text ships alongside in `freebios/README.txt`.

The macOS desktop frontend runs the existing melonDS dylib in a dedicated child process for each game session. This uses the same executable and adds no bundled core or firmware.
