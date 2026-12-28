// LAN-E5. Link with the just-built core and run in a fresh temporary directory.
// Generate a mapper-0 test cartridge in memory. No user's ROM or saves are read.
#include <libretro.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(ok) do { if (!(ok)) { fprintf(stderr, "probe failed at line %d\n", __LINE__); exit(1); } } while (0)
static unsigned frame, videos, samples;
static FILE *av;

static bool environment(unsigned cmd, void *data) {
    return cmd == RETRO_ENVIRONMENT_SET_PIXEL_FORMAT &&
           *(enum retro_pixel_format *)data == RETRO_PIXEL_FORMAT_XRGB8888;
}
static void video(const void *p, unsigned w, unsigned h, size_t pitch) {
    CHECK(p && w && h && pitch >= w * 4);
    videos++;
    if (frame % 60 == 59)
        for (unsigned y = 0; y < h; y++)
            CHECK(fwrite((const uint8_t *)p + y * pitch, 4, w, av) == w);
}
static size_t batch(const int16_t *p, size_t n) {
    samples += n;
    CHECK(fwrite(p, 4, n, av) == n);
    return n;
}
static void audio(int16_t left, int16_t right) {
    int16_t pair[] = {left, right};
    batch(pair, 1);
}
static void poll(void) {}
static int16_t input(unsigned port, unsigned dev, unsigned idx, unsigned id) {
    return dev == RETRO_DEVICE_JOYPAD && !idx && port < 2 &&
           id == RETRO_DEVICE_ID_JOYPAD_A && ((frame / (7 + port)) & 1);
}

int main(void) {
    static uint8_t rom[16 + 16384 + 8192] = {'N','E','S',26,1,1,2};
    // Reset at $8000. Latch both pads, store A buttons and a counter in SRAM.
    const uint8_t code[] = {
        0x78, 0xa9,1, 0x8d,0x16,0x40, 0xa9,0, 0x8d,0x16,0x40,
        0xad,0x16,0x40, 0x8d,0,0x60, 0xad,0x17,0x40, 0x8d,1,0x60,
        0xee,2,0x60, 0x4c,1,0x80
    };
    memcpy(rom + 16, code, sizeof(code));
    rom[16 + 0x3ffd] = 0x80;
    FILE *cart = fopen("probe.nes", "wb");
    CHECK(cart && fwrite(rom, 1, sizeof(rom), cart) == sizeof(rom) && !fclose(cart));
    av = fopen("av.bin", "wb");
    CHECK(av);
    retro_set_environment(environment);
    retro_set_video_refresh(video);
    retro_set_audio_sample(audio);
    retro_set_audio_sample_batch(batch);
    retro_set_input_poll(poll);
    retro_set_input_state(input);
    retro_init();
    struct retro_system_info info = {0};
    retro_get_system_info(&info);
    CHECK(!strcmp(info.library_name, "FCEUmm"));
    struct retro_game_info game = {"probe.nes", rom, sizeof(rom), NULL};
    CHECK(retro_load_game(&game));
    const size_t size = retro_serialize_size();
    const size_t ram = retro_get_memory_size(RETRO_MEMORY_SAVE_RAM);
    CHECK(size && ram);
    void *state = calloc(1, size);
    CHECK(state);
    for (frame = 0; frame < 660; frame++) {
        retro_run();
        if (frame % 60 != 59) continue;
        CHECK(retro_serialize(state, size));
        FILE *out = fopen(frame == 59 ? "initial.bin" : "checkpoints.bin", frame <= 119 ? "wb" : "ab");
        CHECK(out && fwrite(state, 1, size, out) == size);
        CHECK(fwrite(retro_get_memory_data(RETRO_MEMORY_SAVE_RAM), 1, ram, out) == ram);
        CHECK(!fclose(out));
    }
    CHECK(!fclose(av) && videos == frame && samples);
    printf("%s %s state=%zu sram=%zu video=%u samples=%u\n",
           info.library_name, info.library_version, size, ram, videos, samples);
    free(state);
    retro_unload_game();
    retro_deinit();
    CHECK(!remove("probe.nes"));
    return 0;
}
