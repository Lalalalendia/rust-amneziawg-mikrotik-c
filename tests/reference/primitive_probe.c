/* Offline synthetic primitive measurement, independent of proxy runtime. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>
#include "blake2s.h"
#include "chacha20.h"

enum operation { HASH, MAC, STREAM };

#define ITERATIONS 10000u

static const uint8_t key[32] = {
    0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,
    0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,
    0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,
    0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a,0x5a
};
static const uint8_t nonce[12] = {
    0x23,0x23,0x23,0x23,0x23,0x23,0x23,0x23,0x23,0x23,0x23,0x23
};

static int64_t now_ns(void) {
    struct timespec value;
    if (clock_gettime(CLOCK_MONOTONIC, &value) != 0) return -1;
    return (int64_t)value.tv_sec * INT64_C(1000000000) + value.tv_nsec;
}

static uint64_t sample(enum operation op, uint8_t *data, size_t length) {
    uint8_t digest[32];
    switch (op) {
    case HASH:
        blake2s_256(data, length, digest);
        return (uint64_t)digest[0] + digest[31];
    case MAC:
        blake2s_128mac(key, data, length, digest);
        return (uint64_t)digest[0] + digest[15];
    case STREAM:
        chacha20_xor(key, nonce, data, (int)length);
        return (uint64_t)data[0] + data[length - 1];
    }
    return 0;
}

static int measure(enum operation op, const char *name, size_t length) {
    uint8_t data[4096];
    for (size_t i = 0; i < sizeof(data); ++i) data[i] = (uint8_t)i;
    uint64_t checksum = 0;
    int64_t start = now_ns();
    if (start < 0) return 2;
    for (unsigned i = 0; i < ITERATIONS; ++i) {
        ++data[0];
        checksum += sample(op, data, length);
    }
    int64_t stop = now_ns();
    if (stop <= start) return 2;
    printf("%s\t%zu\t%u\t%" PRId64 "\t%" PRIu64 "\n",
           name, length, ITERATIONS, stop - start, checksum);
    return 0;
}

int main(void) {
    const size_t sizes[] = {64, 1024, 4096};
    const char *names[] = {"hash", "mac", "stream"};
    for (int op = HASH; op <= STREAM; ++op)
        for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); ++i)
            if (measure((enum operation)op, names[op], sizes[i]) != 0) return 2;
    return 0;
}
