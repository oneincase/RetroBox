# RetroBox Bundled Cores & Third-Party Material

## Android ARM64

The Android APK and App Bundle (`arm64-v8a`) bundle only the FCEUmm core from the [pinned source revision](https://github.com/libretro/libretro-fceumm/tree/e13f3b02101e8e2a73633dd4f86c5a2ee2def8df). Both Debug APK and Release APK/AAB package `assets/licenses/RetroBox-LICENSE`, `assets/licenses/THIRD_PARTY.md`, `assets/licenses/PRIVACY.md`, `assets/licenses/NES_CORE.md`, `assets/licenses/build-android.sh`, and `assets/licenses/fceumm/` (upstream GPL-2.0 text, authors, build script, and unmodified `source.tgz`). See [Android build instructions](./android/README.md) and [Android privacy/compatibility notes](./android/PRIVACY.md). No game or BIOS is shipped. The full platform matrix below describes desktop targets.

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
| Citra (fork) | 3DS | libretro/citra @ `ffd1281b76c0bc1ef3f71c711eed8f2a2b8d1ad3` | GPL-2.0+ | Patched with `citra-libretro-{macos-vulkan,queue,validation,savestate,devicelost,d16rg8,swshaders,reload3ds}.patch` in [`prototype/scripts/`](../prototype/scripts/); source offer via upstream commit + repo patch series |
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
