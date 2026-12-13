/* Pure reference parsing only: no proxy initialization, sockets or DNS. */
#include <arpa/inet.h>
#include <stdio.h>
#include <string.h>
#include "proxy.h"
#include "base64.h"

/* Normalize literal addresses for comparison. No hostname resolution. */
static const char *normalize_host(const char *host, char *out, size_t size) {
    struct in_addr v4;
    struct in6_addr v6;
    if (inet_pton(AF_INET, host, &v4) == 1)
        return inet_ntop(AF_INET, &v4, out, (socklen_t)size);
    if (inet_pton(AF_INET6, host, &v6) == 1)
        return inet_ntop(AF_INET6, &v6, out, (socklen_t)size);
    return NULL;
}

static void listen_case(const char *input) {
    char host[256], address[INET6_ADDRSTRLEN];
    uint16_t port;
    if (parse_host_port(input, host, sizeof(host), &port) != 0) {
        puts("reject");
        return;
    }
    /* Mirror only the address projection in proxy.c:1893-1913. */
    const char *normalized = normalize_host(host, address, sizeof(address));
    printf("ok|%s|%u\n", normalized ? normalized : "0.0.0.0", (unsigned)port);
}

static void remote_case(const char *input) {
    char host[256], address[INET6_ADDRSTRLEN];
    portset_t ports;
    if (parse_host_ports(input, host, sizeof(host), &ports) != 0) {
        puts("reject");
        return;
    }
    const char *normalized = normalize_host(host, address, sizeof(address));
    printf("ok|%s|%u", normalized ? normalized : host, (unsigned)ports.total);
    for (unsigned i = 0; i < ports.n; ++i)
        printf("|%u-%u", (unsigned)ports.r[i].lo, (unsigned)ports.r[i].hi);
    putchar('\n');
}

static void key_case(const char *input) {
    unsigned char key[32];
    if (base64_decode(input, strlen(input), key, sizeof(key)) != 32) {
        puts("reject");
        return;
    }
    fputs("ok|", stdout);
    for (size_t i = 0; i < sizeof(key); ++i)
        printf("%02x", (unsigned)key[i]);
    putchar('\n');
}

int main(void) {
    char line[4096];
    while (fgets(line, sizeof(line), stdin)) {
        char *end = strchr(line, '\n');
        if (!end || line[1] != '\t') return 2;
        *end = '\0';
        switch (line[0]) {
        case 'L': listen_case(line + 2); break;
        case 'R': remote_case(line + 2); break;
        case 'K': key_case(line + 2); break;
        default: return 2;
        }
    }
    return ferror(stdin) ? 2 : 0;
}
