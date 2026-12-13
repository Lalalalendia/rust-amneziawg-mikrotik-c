/* Offline cost probe using the frozen C transform API, not the proxy loop. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "transform.h"
#include "fastrand.h"

enum { CORPUS = 64, ROUNDS = 256, SAMPLES = 5, CAP = 1500, HEAD = 16 };
static const char *names[] = {"identity", "fixed_pad", "fixed_hp", "range_hp"};
static uint8_t native[CORPUS][CAP], wire[CORPUS][CAP], work[CORPUS][CAP + HEAD];

static void require(int ok) {
    if (!ok) {
        fputs("C probe contract failed\n", stderr);
        exit(1);
    }
}

static void configure(awg_config_t *cfg, int id, int mode) {
    memset(cfg, 0, sizeof(*cfg));
    cfg->mode = mode;
    cfg->jmin = 2;
    cfg->jmax = 8;
    memset(cfg->server_pub, 0x11, 32);
    memset(cfg->client_pub, 0x22, 32);
    cfg->s1 = cfg->s2 = cfg->s3 = cfg->s4 = id ? HEAD : 0;
    cfg->hp_on = id >= 2;
    if (cfg->hp_on) memset(cfg->hp_key, 0x33, 32);
    hrange_t *headers[] = {&cfg->h1, &cfg->h2, &cfg->h3, &cfg->h4};
    for (unsigned i = 0; i < 4; i++) {
        uint32_t low = id ? (i + 1) * 100 : i + 1;
        *headers[i] = (hrange_t){low, low + (id == 3 ? 31 : 0)};
    }
    const char *why;
    require(config_validate(cfg, &why) == 0);
    config_compute(cfg);
}

static uint64_t now_ns(void) {
    struct timespec t;
    require(clock_gettime(CLOCK_MONOTONIC, &t) == 0);
    return (uint64_t)t.tv_sec * 1000000000u + (uint64_t)t.tv_nsec;
}

static uint8_t *encode(awg_config_t *cfg, uint8_t *buf, int n,
                       fastrand_t *rng, int expected) {
    int length = 0, prelude = 0;
    uint8_t *out = transform_outbound(buf, HEAD, n, cfg, fastrand_u64(rng),
                                     &length, &prelude);
    require(out && length == expected && !prelude);
    return out;
}

static uint8_t *decode(awg_config_t *cfg, uint8_t *buf, int n, int expected) {
    int length = 0;
    uint8_t *out = transform_inbound(buf, n, cfg, &length);
    require(out && length == expected);
    return out;
}

static void prepare(awg_config_t *tx, awg_config_t *rx, int n, int w) {
    fastrand_t rng;
    fastrand_init(&rng, 0x94d049bb133111ebULL);
    for (unsigned i = 0; i < CORPUS; i++) {
        memset(native[i], 0x5a, (size_t)n);
        native[i][0] = 4;
        memset(native[i] + 1, 0, 3);
        for (unsigned j = 0; j < 8; j++)
            native[i][8 + j] = (uint8_t)((uint64_t)i >> (8 * j));
        memcpy(work[i] + HEAD, native[i], (size_t)n);
        memcpy(wire[i], encode(tx, work[i], n, &rng, w), (size_t)w);
        memcpy(work[i], wire[i], (size_t)w);
        require(memcmp(decode(rx, work[i], w, n), native[i], (size_t)n) == 0);
    }
}

static uint64_t timed(awg_config_t *cfg, int n, int w, int outbound, int rounds) {
    uint64_t elapsed = 0;
    fastrand_t rng;
    fastrand_init(&rng, 0x8b8b8b8b1a2b3c4dULL);
    for (int round = 0; round < rounds; round++) {
        /* The C transform mutates input. Reset outside each 64-op interval. */
        for (int i = 0; i < CORPUS; i++) {
            if (outbound) memcpy(work[i] + HEAD, native[i], (size_t)n);
            else memcpy(work[i], wire[i], (size_t)w);
        }
        uint64_t start = now_ns();
        for (int i = 0; i < CORPUS; i++) {
            uint8_t *out = outbound ? encode(cfg, work[i], n, &rng, w)
                                    : decode(cfg, work[i], w, n);
            __asm__ volatile("" : : "r"(out) : "memory");
        }
        elapsed += now_ns() - start;
    }
    return elapsed;
}

int main(void) {
    const int sizes[] = {64, 512, 1200, 1400};
    puts("profile,native_bytes,wire_bytes,operation,repetition,packets,elapsed_ns");
    for (int id = 0; id < 4; id++) {
        awg_config_t tx, rx;
        configure(&tx, id, AWG_MODE_NORMAL);
        configure(&rx, id, AWG_MODE_REVERSE);
        for (unsigned s = 0; s < sizeof(sizes) / sizeof(sizes[0]); s++) {
            int n = sizes[s], w = n + (id ? HEAD : 0);
            prepare(&tx, &rx, n, w);
            for (int outbound = 1; outbound >= 0; outbound--) {
                awg_config_t *cfg = outbound ? &tx : &rx;
                (void)timed(cfg, n, w, outbound, 4);
                for (int rep = 0; rep < SAMPLES; rep++) {
                    uint64_t ns = timed(cfg, n, w, outbound, ROUNDS);
                    printf("%s,%d,%d,%s,%d,%d,%llu\n", names[id], n, w,
                           outbound ? "encode" : "decode", rep,
                           CORPUS * ROUNDS, (unsigned long long)ns);
                }
            }
        }
    }
    return ferror(stdout) ? 1 : 0;
}
