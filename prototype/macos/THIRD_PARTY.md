# Bundled NES core

`fceumm_libretro.dylib` is built from the official libretro-fceumm source and is distributed separately from the RetroBox application logic. Its license text is included in `fceumm-COPYING`. Rebuild or replace the core with `RETROBOX_NES_CORE_SOURCE` when producing a release for another architecture.

The application does not bundle game ROMs. Users must select ROM files they legally own through the file picker.
