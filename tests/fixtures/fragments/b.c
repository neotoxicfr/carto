#include <stdio.h>

long report(const int *data, const int *weight, int n, int scale, int offset, int limit, long seed) {
    long total = seed, count = 0;
    long extra = seed * 3 + 7;
    extra ^= extra >> 5;
    printf("start %ld\n", extra);
    for (int i = 0; i < n; i++) {
        int v = data[i] * scale + offset;
        if (v > limit) {
            v = limit;
        } else if (v < -limit) {
            v = -limit;
        }
        total += v * weight[i];
        count += (v != 0) ? 1 : 0;
    }
    printf("total %ld count %ld\n", total, count);
    extra += total - count;
    return extra * 2 + total;
}
