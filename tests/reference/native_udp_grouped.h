/* Positive-stimulus source for the synthetic localhost GRO experiment.
 * Included by native_udp_load.c after its fixture and output helpers. */
#ifndef NATIVE_UDP_GROUPED_H
#define NATIVE_UDP_GROUPED_H
#define SOURCE_GROUP 8

static ssize_t send_group(int fd, struct sockaddr_in *peer, struct iovec *vectors,
                          size_t count, size_t length) {
    struct msghdr message = {0};
    union {
        struct cmsghdr align;
        unsigned char bytes[CMSG_SPACE(sizeof(uint16_t))];
    } control = {0};
    message.msg_name = peer;
    message.msg_namelen = sizeof(*peer);
    message.msg_iov = vectors;
    message.msg_iovlen = count;
    if (count > 1) {
        uint16_t segment = (uint16_t)length;
        message.msg_control = control.bytes;
        message.msg_controllen = sizeof(control.bytes);
        struct cmsghdr *cmsg = CMSG_FIRSTHDR(&message);
        require(cmsg != NULL, "GSO source cmsg");
        cmsg->cmsg_level = IPPROTO_UDP;
        /* Linux UDP_SEGMENT; avoid dependency on a recent libc header. */
        cmsg->cmsg_type = 103;
        cmsg->cmsg_len = CMSG_LEN(sizeof(segment));
        memcpy(CMSG_DATA(cmsg), &segment, sizeof(segment));
    }
    return sendmsg(fd, &message, MSG_DONTWAIT);
}

static void send_grouped_load(int fd, struct sockaddr_in peer, uint32_t word,
                              size_t size, uint64_t planned, uint64_t rate,
                              uint64_t start, uint8_t *seen) {
    uint8_t storage[SOURCE_GROUP][CAP];
    struct iovec vectors[SOURCE_GROUP];
    size_t padding = wire_padding(word), length = size + padding;
    uint64_t attempted = 0, next = 0, end = start + planned * NS / rate;
    wait_until(start);
    uint64_t began = now(CLOCK_MONOTONIC), cpu = now(CLOCK_PROCESS_CPUTIME_ID);
    while (next < planned) {
        uint64_t current = now(CLOCK_MONOTONIC);
        if (current >= end) break;
        uint64_t slot = (current - start) * rate / NS;
        /* Drop missed complete groups; never replay a group already attempted. */
        uint64_t first = slot / SOURCE_GROUP * SOURCE_GROUP;
        if (first < next) first = next;
        if (first >= planned) break;
        uint64_t last = first + SOURCE_GROUP;
        if (last > planned) last = planned;
        uint64_t deadline = start + ((last - 1) * NS + rate - 1) / rate;
        if (current < deadline) {
            wait_until(deadline);
            continue;
        }
        size_t count = (size_t)(last - first);
        for (size_t i = 0; i < count; ++i) {
            uint8_t *native = storage[i] + padding;
            memset(native, 0x59, size);
            put_le(native, word, 4);
            put_le(native + 4, 1, 4);
            put_le(native + 8, first + i + 1, 8);
            uint8_t *packet = native;
#ifdef AWG_PROTECTED_FIXTURES
            if (padding) {
                put_le(native, 4, 4);
                packet = fixture_encode(storage[i], size, start + first + i);
            }
#endif
            vectors[i] = (struct iovec){packet, length};
        }
        next = last;
        attempted += count;
        ssize_t sent = send_group(fd, &peer, vectors, count, length);
        if (sent == (ssize_t)(count * length)) {
            memset(seen + first, 1, count);
        } else {
            /* No silent fallback or partial-success assumption: the positive
             * stimulus must actually use GSO, or the experiment is invalid. */
            require(sent < 0 && (errno == EAGAIN || errno == EWOULDBLOCK ||
                                 errno == EINTR || errno == ENOBUFS),
                    "grouped source sendmsg (UDP_SEGMENT required)");
        }
    }
    wait_until(end);
    uint64_t elapsed = now(CLOCK_MONOTONIC) - began;
    uint64_t used = now(CLOCK_PROCESS_CPUTIME_ID) - cpu;
    printf("%" PRIu64 " %" PRIu64 " %" PRIu64 "\n", attempted, elapsed, used);
    output(seen, (size_t)planned);
}
#endif
