# Bundled emulator cores and third-party material

All emulator cores are built from official upstream sources (`scripts/build-cores.sh`) and are distributed separately from the RetroBox application logic. The application does not bundle game ROMs. Users must select ROM files they legally own through the file picker.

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

## LEGAL-001 open decisions before public release

1. Snes9x and Genesis Plus GX licenses forbid commercial redistribution. For a commercial release, replace them (e.g. bsnes, GPLv3, for SNES) or obtain permission. Personal and non-commercial distribution is within the license terms.
2. Each release must ship the full license text of every bundled core and record the upstream commit the binaries were built from.

## Bundled BIOS

`freebios/bios7.bin` and `freebios/bios9.bin` are the custom NDS ARM7/ARM9 BIOS replacement by Gilead Kutnick (BSD-2-Clause, not derived from Nintendo's BIOS). The full license text ships alongside in `freebios/README.txt`.
