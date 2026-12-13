/* Test-only fixture codec; links the frozen reference implementation.
 * Synthetic public inputs only. Never use as a runtime entropy source. */
#ifndef PROTECTED_UDP_FIXTURE_H
#define PROTECTED_UDP_FIXTURE_H
#include "transform.h"
#include "blake2s.h"

#define FIXTURE_PAD 16
static awg_config_t fixture_cfg;
static int fixture_enabled;

static void fixture_init(void) {
    const char *name = getenv("AWG_TEST_FIXTURE_PROFILE");
    if (!name) return;
    int hp = !strcmp(name, "fixed_hp") || !strcmp(name, "range_hp");
    int range = !strcmp(name, "range_hp");
    require(hp || !strcmp(name, "fixed_pad"), "unknown fixture profile");
    fixture_enabled = 1;
    fixture_cfg.mode = AWG_MODE_REVERSE;
    fixture_cfg.jmin = 2;
    fixture_cfg.jmax = 8;
    fixture_cfg.s1 = fixture_cfg.s2 = fixture_cfg.s3 = fixture_cfg.s4 = FIXTURE_PAD;
    fixture_cfg.hp_on = hp;
    memset(fixture_cfg.server_pub, 0x11, 32);
    memset(fixture_cfg.client_pub, 0x22, 32);
    if (hp) memset(fixture_cfg.hp_key, 0x33, 32);
    hrange_t *headers[] = {&fixture_cfg.h1, &fixture_cfg.h2, &fixture_cfg.h3, &fixture_cfg.h4};
    for (unsigned i = 0; i < 4; ++i) {
        uint32_t low = (i + 1) * 100;
        *headers[i] = (hrange_t){low, low + (range ? 31 : 0)};
    }
    const char *why = NULL;
    require(config_validate(&fixture_cfg, &why) == 0, "fixture configuration");
    config_compute(&fixture_cfg);
}

static uint8_t *fixture_encode(uint8_t *storage, size_t size, uint64_t seed) {
    int length = 0, prelude = 0;
    uint8_t *wire = transform_outbound(storage, FIXTURE_PAD, (int)size,
                                       &fixture_cfg, seed, &length, &prelude);
    require(wire == storage && length == (int)size + FIXTURE_PAD && !prelude,
            "fixture encode");
    return wire;
}

static uint8_t *fixture_decode(uint8_t *wire, size_t size) {
    int length = 0;
    require(size >= FIXTURE_PAD && size <= 1500, "fixture wire length");
    uint8_t *native = transform_inbound(wire, (int)size, &fixture_cfg, &length);
    require(native == wire + FIXTURE_PAD && length == (int)size - FIXTURE_PAD,
            "fixture decode");
    return native;
}

/* Startup admission independently checks the transmitted MAC before the
 * reference decoder rewrites it. Only synthetic initiation is accepted. */
static void fixture_decode_startup(void) {
    uint8_t wire[1501], plain[148], mac[16];
    size_t n = fread(wire, 1, sizeof(wire), stdin);
    require(!ferror(stdin) && n == FIXTURE_PAD + sizeof(plain), "startup size");
    memcpy(plain, wire + FIXTURE_PAD, sizeof(plain));
    if (fixture_cfg.hp_on)
        chacha20_xor(fixture_cfg.hp_key, wire, plain, sizeof(plain));
    require(hrange_contains(&fixture_cfg.h1, (uint32_t)get_le(plain, 4)),
            "startup header");
    blake2s_128mac(fixture_cfg.mac1key_in, plain, 116, mac);
    require(!memcmp(mac, plain + 116, sizeof(mac)), "startup MAC1");
    uint8_t *native = fixture_decode(wire, n);
    require(get_le(native, 4) == 1, "startup type");
    require(fwrite(native, 1, sizeof(plain), stdout) == sizeof(plain) &&
            !fflush(stdout), "startup output");
}

static void fixture_decode_transport(void) {
    uint8_t wire[1501];
    size_t n = fread(wire, 1, sizeof(wire), stdin);
    require(!ferror(stdin) && n >= FIXTURE_PAD + 32 && n <= 1416, "transport size");
    uint8_t *native = fixture_decode(wire, n);
    require(get_le(native, 4) == 4, "transport type");
    size_t length = n - FIXTURE_PAD;
    require(fwrite(native, 1, length, stdout) == length && !fflush(stdout),
            "transport output");
}
#endif
