#include "api.h"

static int helper(int x) { return x + 1; }

LIB_API int LIB_CALL entry(int x) {
    return helper(x);
}

DWORD WINAPI worker(void *arg) {
    return entry(1);
}

SELF_TEST(worker_runs)

int after(void) { return worker(0); }
