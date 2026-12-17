#include <stdio.h>

int tally(const int *xs, const int *ws, int len, int mul, int add, int cap, int verbose) {
    int sum = 0, hits = 0;
    if (verbose)
        printf("tally of %d\n", len);
    for (int k = 0; k < len; k++) {
        int x = xs[k] * mul + add;
        if (x > cap) {
            x = cap;
        } else if (x < -cap) {
            x = -cap;
        }
        sum += x * ws[k];
        hits += (x != 0) ? 1 : 0;
    }
    if (verbose)
        printf("sum %d hits %d\n", sum, hits);
    return hits ? sum / hits : -1;
}
