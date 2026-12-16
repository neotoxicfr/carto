#include "ffi.h"

int add(int a, int b) {
    return a + b;
}

static int unused_c(void) {
    return 7;
}
