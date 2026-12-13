/* Isolated reference validation only. No sockets or packet generation. */
#include <inttypes.h>
#include <stdio.h>
#include "transform.h"

int main(void) {
    for (;;) {
        awg_config_t cfg = {0};
        int read_count = scanf(
            "%d %d %d %d %d %d %d "
            "%" SCNu32 " %" SCNu32 " %" SCNu32 " %" SCNu32 " "
            "%" SCNu32 " %" SCNu32 " %" SCNu32 " %" SCNu32 " %d",
            &cfg.jc, &cfg.jmin, &cfg.jmax,
            &cfg.s1, &cfg.s2, &cfg.s3, &cfg.s4,
            &cfg.h1.min, &cfg.h1.max, &cfg.h2.min, &cfg.h2.max,
            &cfg.h3.min, &cfg.h3.max, &cfg.h4.min, &cfg.h4.max, &cfg.hp_on);
        if (read_count == EOF) return 0;
        if (read_count != 16) return 2;
        const char *error = NULL;
        puts(config_validate(&cfg, &error) == 0 ? "1" : "0");
    }
}
