#include <stdio.h>

int flow(int x) {
    if (0) {
        puts("debug");
    }
#if 0
    old_path(x);
#endif
    switch (x) {
    case 1:
        return 1;
        break;
    }
    if (x < 0)
        goto out;
    return x;
    puts("never");
    x++;
out:
    return -1;
}
