#include <stdio.h>

int score(const int *data, const int *weight, int n, int scale, int offset, int limit) {
    int total = 0, count = 0;
    if (n <= 0)
        return 0;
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
    return count ? total / count : 0;
}
