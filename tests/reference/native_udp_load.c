/* Bounded synthetic localhost load generator/receiver for performance tests.
 * No external address or production protocol processing. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include <arpa/inet.h>
#include <errno.h>
#include <inttypes.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define NS UINT64_C(1000000000)
#define CAP 1501
#define BATCH 32
#define TAIL UINT64_C(300000000)

static void require(int ok, const char *why) {
    if (!ok) {
        fprintf(stderr, "native UDP probe: %s\n", why);
        exit(1);
    }
}

static uint64_t number(const char *arg) {
    char *end = NULL;
    errno = 0;
    unsigned long long value = strtoull(arg, &end, 10);
    require(!errno && end != arg && !*end && *arg != '-', "invalid argument");
    return (uint64_t)value;
}

static uint64_t now(clockid_t clock) {
    struct timespec t;
    require(clock_gettime(clock, &t) == 0, "clock_gettime");
    return (uint64_t)t.tv_sec * NS + (uint64_t)t.tv_nsec;
}

static void wait_until(uint64_t deadline) {
    for (;;) {
        uint64_t current = now(CLOCK_MONOTONIC);
        if (current >= deadline) return;
        if (deadline - current > 250000) {
            uint64_t wake = deadline - 100000;
            struct timespec t = {(time_t)(wake / NS), (long)(wake % NS)};
            int result = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &t, NULL);
            require(result == 0 || result == EINTR, "clock_nanosleep");
        }
    }
}

static void put_le(uint8_t *dst, uint64_t value, unsigned bytes) {
    for (unsigned i = 0; i < bytes; ++i) dst[i] = (uint8_t)(value >> (8 * i));
}

static uint64_t get_le(const uint8_t *src, unsigned bytes) {
    uint64_t result = 0;
    for (unsigned i = 0; i < bytes; ++i) result |= (uint64_t)src[i] << (8 * i);
    return result;
}

#ifdef AWG_PROTECTED_FIXTURES
#include "protected_udp_fixture.h"
#endif

static size_t wire_padding(uint32_t word) {
#ifdef AWG_PROTECTED_FIXTURES
    if (fixture_enabled && word == 400) return FIXTURE_PAD;
#else
    (void)word;
#endif
    return 0;
}

static void output(const uint8_t *bitmap, size_t planned) {
    require(fwrite(bitmap, 1, planned, stdout) == planned && !fflush(stdout), "result output");
}

static void send_load(int fd, struct sockaddr_in peer, uint32_t word, size_t size,
                      uint64_t planned, uint64_t rate, uint64_t start, uint8_t *seen,
                      unsigned marker) {
    uint8_t storage[CAP];
    size_t padding = wire_padding(word);
    uint8_t *data = storage + padding;
    memset(data, (int)marker, size);
    put_le(data, word, 4);
    put_le(data + 4, 1, 4);
    uint64_t attempted = 0, next = 0, end = start + planned * NS / rate;
    wait_until(start);
    uint64_t began = now(CLOCK_MONOTONIC), cpu = now(CLOCK_PROCESS_CPUTIME_ID);
    while (next < planned) {
        uint64_t current = now(CLOCK_MONOTONIC);
        if (current >= end) break;
        uint64_t slot = (current - start) * rate / NS;
        if (slot < next) slot = next;
        if (slot >= planned) break;
        uint64_t deadline = start + (slot * NS + rate - 1) / rate;
        if (current < deadline) {
            wait_until(deadline);
            continue;
        }
        next = slot + 1;
        attempted++;
        put_le(data + 8, slot + 1, 8);
        uint8_t *packet = data;
#ifdef AWG_PROTECTED_FIXTURES
        if (padding) {
            /* The synthetic transform mutates the transport header. Restore
             * it each time; seed is for test fixtures, not real traffic. */
            put_le(data, 4, 4);
            put_le(data + 4, 1, 4);
            packet = fixture_encode(storage, size, start + slot);
        }
#endif
        size_t length = size + padding;
        ssize_t n = sendto(fd, packet, length, MSG_DONTWAIT,
                           (const struct sockaddr *)&peer, sizeof(peer));
        if (n == (ssize_t)length) seen[slot] = 1;
        else require(n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK ||
                               errno == EINTR || errno == ENOBUFS), "sendto");
    }
    wait_until(end);
    uint64_t elapsed = now(CLOCK_MONOTONIC) - began;
    uint64_t used = now(CLOCK_PROCESS_CPUTIME_ID) - cpu;
    printf("%" PRIu64 " %" PRIu64 " %" PRIu64 "\n", attempted, elapsed, used);
    output(seen, (size_t)planned);
}

static void receive_load(int fd, struct sockaddr_in peer, uint32_t word, size_t size,
                         uint64_t planned, uint64_t rate, uint64_t start, uint8_t *seen,
                         unsigned marker) {
    uint8_t data[BATCH][CAP], expected[CAP];
    size_t padding = wire_padding(word);
    struct sockaddr_in sources[BATCH];
    struct iovec vectors[BATCH];
    struct mmsghdr messages[BATCH];
    uint64_t end = start + planned * NS / rate;
    uint64_t tail = 0, cpu = now(CLOCK_PROCESS_CPUTIME_ID);
    memset(expected, (int)marker, sizeof(expected));
    for (unsigned i = 0; i < BATCH; ++i) {
        vectors[i].iov_base = data[i];
        vectors[i].iov_len = CAP;
    }
    while (now(CLOCK_MONOTONIC) < end + TAIL) {
        memset(messages, 0, sizeof(messages));
        for (unsigned i = 0; i < BATCH; ++i) {
            messages[i].msg_hdr.msg_name = &sources[i];
            messages[i].msg_hdr.msg_namelen = sizeof(sources[i]);
            messages[i].msg_hdr.msg_iov = &vectors[i];
            messages[i].msg_hdr.msg_iovlen = 1;
        }
        int n = recvmmsg(fd, messages, BATCH, MSG_DONTWAIT, NULL);
        if (n < 0) {
            require(errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR, "recvmmsg");
            struct pollfd entry = {fd, POLLIN, 0};
            int result = poll(&entry, 1, 5);
            require((result >= 0 || errno == EINTR) && !(entry.revents & POLLNVAL), "poll");
            continue;
        }
        uint64_t arrived = now(CLOCK_MONOTONIC);
        for (int i = 0; i < n; ++i) {
            require(messages[i].msg_len == size + padding &&
                    !(messages[i].msg_hdr.msg_flags & MSG_TRUNC) &&
                    messages[i].msg_hdr.msg_namelen == sizeof(sources[i]) &&
                    sources[i].sin_family == AF_INET &&
                    sources[i].sin_addr.s_addr == peer.sin_addr.s_addr &&
                    sources[i].sin_port == peer.sin_port, "source or datagram length");
            uint8_t *packet = data[i];
#ifdef AWG_PROTECTED_FIXTURES
            if (padding) packet = fixture_decode(packet, size + padding);
#endif
            require(get_le(packet, 4) == (padding ? 4 : word) &&
                    get_le(packet + 4, 4) == 1 &&
                    !memcmp(packet + 16, expected + 16, size - 16), "payload corruption");
            uint64_t seq = get_le(packet + 8, 8);
            require(seq > 0 && seq <= planned && !seen[seq - 1], "duplicate or invalid sequence");
            seen[seq - 1] = 1;
            tail += arrived >= end;
        }
    }
    printf("%" PRIu64 " %" PRIu64 "\n", tail, now(CLOCK_PROCESS_CPUTIME_ID) - cpu);
    output(seen, (size_t)planned);
}

int main(int argc, char **argv) {
#ifdef AWG_PROTECTED_FIXTURES
    fixture_init();
    if (argc == 2 && !strcmp(argv[1], "decode-startup")) {
        require(fixture_enabled, "fixture profile required");
        fixture_decode_startup();
        return 0;
    }
    if (argc == 2 && !strcmp(argv[1], "decode-transport")) {
        require(fixture_enabled, "fixture profile required");
        fixture_decode_transport();
        return 0;
    }
#endif
    require(argc == 9 || argc == 10, "mode fd peer_port word bytes planned rate start_ns [marker]");
    uint64_t marker = argc == 10 ? number(argv[9]) : 0x59;
    require(marker <= UINT8_MAX, "payload marker bounds");
    uint64_t fd_arg = number(argv[2]), port = number(argv[3]), word = number(argv[4]);
    uint64_t size = number(argv[5]), planned = number(argv[6]), rate = number(argv[7]);
    uint64_t start = number(argv[8]), current = now(CLOCK_MONOTONIC);
    require(fd_arg <= INT32_MAX && port > 0 && port <= UINT16_MAX && word <= UINT32_MAX &&
            size >= 32 && size <= 1400 && planned > 0 && planned <= 2000000 &&
            rate > 0 && rate <= 1000000 && planned <= 4 * rate &&
            start > current && start - current <= 2 * NS, "argument bounds");
    int fd = (int)fd_arg, kind = 0;
    socklen_t len = sizeof(kind);
    require(getsockopt(fd, SOL_SOCKET, SO_TYPE, &kind, &len) == 0 && kind == SOCK_DGRAM,
            "UDP socket required");
    struct sockaddr_in local, peer;
    len = sizeof(local);
    require(getsockname(fd, (struct sockaddr *)&local, &len) == 0 &&
            len == sizeof(local) && local.sin_family == AF_INET &&
            local.sin_addr.s_addr == htonl(INADDR_LOOPBACK), "localhost socket required");
    memset(&peer, 0, sizeof(peer));
    peer.sin_family = AF_INET;
    peer.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    peer.sin_port = htons((uint16_t)port);
    uint8_t *seen = calloc((size_t)planned, 1);
    require(seen != NULL, "bitmap allocation");
    if (!strcmp(argv[1], "send"))
        send_load(fd, peer, (uint32_t)word, (size_t)size, planned, rate, start, seen, (unsigned)marker);
    else if (!strcmp(argv[1], "receive"))
        receive_load(fd, peer, (uint32_t)word, (size_t)size, planned, rate, start, seen, (unsigned)marker);
    else require(0, "unknown mode");
    free(seen);
    return 0;
}
