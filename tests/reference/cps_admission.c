/* Reference validation/size queries only. Never invoke generation. */
#include <stdio.h>
#include <string.h>
#include "cps.h"

int main(void) {
    char line[8194];
    while (fgets(line, sizeof(line), stdin)) {
        char *end = strchr(line, '\n');
        if (!end) return 2;
        *end = '\0';
        cps_template_t shape;
        if (cps_parse(line, &shape) != 0) {
            puts("reject");
            continue;
        }
        printf("ok|%d|%d|%d\n", shape.nseg, cps_max_size(&shape), shape.static_used);
    }
    return ferror(stdin) ? 2 : 0;
}
