/* Projection of the native type/length predicates in transform_outbound_profile.
 * Includes actual pinned constants. No transform, key or network operations. */
#include <inttypes.h>
#include <stdio.h>
#include "transform.h"

static const char *shape(uint32_t type, size_t length) {
    if (length < sizeof(uint32_t)) return "reject";
    if (type == WG_HANDSHAKE_INIT && length == WG_INIT_SIZE) return "initiation";
    if (type == WG_HANDSHAKE_RESPONSE && length == WG_RESP_SIZE) return "response";
    if (type == WG_COOKIE_REPLY && length == WG_COOKIE_SIZE) return "cookie";
    if (type == WG_TRANSPORT_DATA && length >= WG_TRANSPORT_MIN) return "transport";
    return "reject";
}

int main(void) {
    uint32_t type;
    size_t length;
    int read;
    while ((read = scanf("%" SCNu32 " %zu", &type, &length)) == 2)
        puts(shape(type, length));
    return read == EOF && !ferror(stdin) ? 0 : 2;
}
