/* Frozen reference path probe, not a production patch. Synthetic bytes only.
 * Exercise real he_finish and send_batch_gso under a controlled interleaving.
 * The current pinned baseline is expected to lose the selected datagram.
 */
#include "proxy.c"
#include <assert.h>
#include <stdio.h>

static proxy_t fixture;
static pthread_barrier_t selected, replaced;
static int old_pair[2], next_pair[2];
static int result, delivered;

static void barrier(pthread_barrier_t *b) {
    int r = pthread_barrier_wait(b);
    assert(r == 0 || r == PTHREAD_BARRIER_SERIAL_THREAD);
}

static int send_probe(int fd, int *sent) {
    unsigned char byte = 0x5a;
    struct iovec vec = { .iov_base = &byte, .iov_len = sizeof(byte) };
    struct mmsghdr msg = { .msg_hdr = { .msg_iov = &vec, .msg_iovlen = 1 } };
    return send_batch_gso(&fixture, fd, &msg, &vec, 1, NULL, sent,
                          &fixture.st_c2s_gso_msgs, &fixture.st_c2s_gso_segs);
}

static void *sender(void *unused) {
    (void)unused;
    int fd = atomic_load_explicit(&fixture.remote_fd, memory_order_acquire);
    barrier(&selected);
    barrier(&replaced);
    result = send_probe(fd, &delivered);
    return NULL;
}

static void expect_received(int fd) {
    unsigned char byte = 0;
    assert(recv(fd, &byte, 1, MSG_DONTWAIT) == 1 && byte == 0x5a);
}

static void expect_empty(int fd) {
    unsigned char byte = 0;
    assert(recv(fd, &byte, 1, MSG_DONTWAIT) == -1);
    assert(errno == EAGAIN || errno == EWOULDBLOCK);
}

int main(void) {
    alarm(10);
    g_log_level = LOG_ERROR;
    assert(socketpair(AF_UNIX, SOCK_DGRAM, 0, old_pair) == 0);
    assert(socketpair(AF_UNIX, SOCK_DGRAM, 0, next_pair) == 0);
    assert(pthread_mutex_init(&fixture.remote_mu, NULL) == 0);
    assert(pthread_barrier_init(&selected, NULL, 2) == 0);
    assert(pthread_barrier_init(&replaced, NULL, 2) == 0);
    atomic_store(&fixture.remote_fd, old_pair[0]);
    atomic_store(&fixture.remote_fd2, next_pair[0]);
    fixture.remote_alt.sa.ss_family = AF_INET;
    int sent = 0;
    assert(send_probe(old_pair[0], &sent) == 0 && sent == 1);
    expect_received(old_pair[1]);

    pthread_t thread;
    assert(pthread_create(&thread, NULL, sender, NULL) == 0);
    barrier(&selected);
    he_finish(&fixture, 1, 0);
    barrier(&replaced);
    assert(pthread_join(thread, NULL) == 0);
    assert(result == EBADF && delivered == 0);
    expect_empty(old_pair[1]);
    expect_empty(next_pair[1]);

    assert(send_probe(atomic_load(&fixture.remote_fd), &sent) == 0 && sent == 1);
    expect_received(next_pair[1]);
    assert(close(next_pair[0]) == 0);
    assert(close(next_pair[1]) == 0);
    assert(close(old_pair[1]) == 0);
    assert(pthread_mutex_destroy(&fixture.remote_mu) == 0);
    assert(pthread_barrier_destroy(&selected) == 0);
    assert(pthread_barrier_destroy(&replaced) == 0);
    puts("PASS pinned reference: old fd selected, he_finish closes it, batch gets EBADF; both delivery controls pass");
    return 0;
}
