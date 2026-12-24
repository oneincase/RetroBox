# Bundled emulator cores and third-party material

All emulator cores are built from official upstream sources (`prototype/scripts/build-cores.sh`) and are distributed separately from the RetroBox application logic. The application does not bundle game ROMs. Users must select ROM files they legally own through the file picker.

## Vulkan runtime

When present, `libMoltenVK.dylib` is copied into `Contents/Frameworks` so the frontend and PPSSPP use the same loader. The local build uses Homebrew MoltenVK 1.4.2 from [KhronosGroup/MoltenVK](https://github.com/KhronosGroup/MoltenVK). Its Apache-2.0 license is included as `Contents/Resources/MoltenVK-LICENSE`.

The optional macOS Citra build uses libretro/citra at `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3`. The build script applies `citra-libretro-macos-vulkan.patch`, `citra-libretro-queue.patch` and `citra-libretro-validation.patch` from `prototype/scripts/` in that order. They enable headless rendering, synchronize submissions with frontend readback and manage the lifetime of the swapchain images. The experimental core is built separately.

The macOS validation script uses [Khronos Vulkan Validation Layers](https://github.com/KhronosGroup/Vulkan-ValidationLayers) 1.4.357.0 (Apache-2.0) for development only. Its [Homebrew bottle checksums](https://github.com/Homebrew/homebrew-core/blob/fc06878461704657101ae7628312a7d40cb4f027/Formula/v/vulkan-validationlayers.rb) are pinned in the script. The app does not ship this layer.

## Cores

| Core | Platform | Upstream | License | License file | Distribution notes |
|---|---|---|---|---|---|
| fceumm | NES / FDS | libretro-fceumm | GPL-2.0 | `fceumm-COPYING` | freely redistributable with source offer |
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
| Citra fork (Azah / Lime3DS / Mandarine) | 3DS (experimental) | user-supplied fork | GPL-2.0 | upstream COPYING | libretro no longer distributes a 3DS core (Citra takedown, 2024); the dylib is built or obtained by the user and is never bundled |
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
| Ruffle (libretro port) | Flash (SWF) | JesseTG/ruffle_libretro (community port of ruffle-rs/Ruffle) | MIT OR Apache-2.0 (Ruffle upstream) | upstream LICENSE | no prebuilt distribution exists (libretro/Ruffle fork removed, buildbot never shipped one); built locally from source with `build-cores.sh ruffle` (wgpu-core vulkan feature patch + Mach-O string-pool alignment fix); the dylib is never bundled |
| FreeJ2ME | J2ME | hex007/freej2me | GPL-3.0 (with ObjectWeb ASM exception) | upstream LICENSE | freely redistributable; the dylib is a C bridge that launches `java -jar freej2me-lr.jar` from the system directory, so a JDK 8+ `java` on PATH and the jar (built by `build-cores.sh` via ant, applied with `freej2me-macos.patch` on macOS) are user-provided |

## License position (LEGAL-001 resolution)

RetroBox is GPL-3.0 licensed and stays non-commercial. The application source contains no emulator core code: cores are separate third-party components that users build from upstream (`scripts/build-cores.sh`) and load at runtime.

1. Snes9x, Genesis Plus GX, FBNeo and MAME 2003 Plus licenses permit non-commercial redistribution, which matches this project's positioning. A commercial release would require replacing those cores (e.g. bsnes, GPLv3, for SNES) or obtaining permission.
2. Each release must ship the full license text of every bundled core and record the upstream commit the binaries were built from.

## Bundled BIOS

`freebios/bios7.bin` and `freebios/bios9.bin` are the custom NDS ARM7/ARM9 BIOS replacement by Gilead Kutnick (BSD-2-Clause, not derived from Nintendo's BIOS). The full license text ships alongside in `freebios/README.txt`.

The macOS desktop frontend runs the existing melonDS dylib in a dedicated child process for each game session. This uses the same executable and adds no bundled core or firmware.
