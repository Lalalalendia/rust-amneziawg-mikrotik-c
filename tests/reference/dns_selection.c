/* Exercise the pinned static pick_rec directly, without changing hosts or DNS. */
#include <stdio.h>
#include "proxy.c"

static const char *names[] = {
    "-", "192.0.2.1", "2001:db8::1", "192.0.2.2", "2001:db8::2",
    "192.0.2.3", "2001:db8::3", "192.0.2.99"
};

static void literal(struct sockaddr_storage *storage, int id) {
    memset(storage, 0, sizeof(*storage));
    if (strchr(names[id], ':')) {
        struct sockaddr_in6 *ip = (struct sockaddr_in6 *)storage;
        ip->sin6_family = AF_INET6;
        if (inet_pton(AF_INET6, names[id], &ip->sin6_addr) != 1) exit(2);
    } else {
        struct sockaddr_in *ip = (struct sockaddr_in *)storage;
        ip->sin_family = AF_INET;
        if (inet_pton(AF_INET, names[id], &ip->sin_addr) != 1) exit(2);
    }
}

static void emit(const char *ids, int current, int next) {
    struct addrinfo records[8] = {0};
    struct sockaddr_storage addresses[8], active;
    const struct sockaddr *cur = NULL;
    if (current) {
        literal(&active, current);
        cur = (const struct sockaddr *)&active;
    }
    int present = 0;
    for (size_t i = 0; ids[i]; ++i) {
        if (i >= 8 || ids[i] < '1' || ids[i] > '6') exit(2);
        int id = ids[i] - '0';
        literal(&addresses[i], id);
        records[i].ai_addr = (struct sockaddr *)&addresses[i];
        records[i].ai_family = addresses[i].ss_family;
        records[i].ai_addrlen = addresses[i].ss_family == AF_INET ?
            sizeof(struct sockaddr_in) : sizeof(struct sockaddr_in6);
        if (i) records[i-1].ai_next = &records[i];
        if (cur && sa_addr_eq(records[i].ai_addr, cur)) present = 1;
        printf("%s%s", i ? "," : "", names[id]);
    }
    awg_addr_t v4 = {0}, v6 = {0};
    char a[INET6_ADDRSTRLEN], b[INET6_ADDRSTRLEN];
    pick_rec(&v4, records, AF_INET, cur, next);
    pick_rec(&v6, records, AF_INET6, cur, next);
    printf("\t%s\t%d\t%s\t%s\t%d\n", names[current], next,
           v4.len ? sa_str((const struct sockaddr *)&v4.sa, a, sizeof(a)) : "-",
           v6.len ? sa_str((const struct sockaddr *)&v6.sa, b, sizeof(b)) : "-",
           present);
}

int main(void) {
    const char *cases[] = {"1", "2", "135", "642", "123456", "233415", "62153642"};
    puts("records\tcurrent\tnext\tv4\tv6\tpresent");
    for (size_t i = 0; i < sizeof(cases)/sizeof(cases[0]); ++i)
        for (int current = 0; current <= 7; ++current)
            for (int next = 0; next <= 1; ++next)
                emit(cases[i], current, next);
    return ferror(stdout) ? 1 : 0;
}
