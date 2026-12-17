#include "ops.h"
#define CALL(t, f) ((t)api.f)
struct { void *open; } api;
int check_ready(void) { return 1; }
int helper_add(int x) { return x + 1; }
int helper_sub(int x) { return x - 1; }

DEFINE_OP(add)
DEFINE_OP(sub)

int run(int x) {
    GUARD(0);
    int h = CALL(int (*)(const char *,
                         int), open)(NAME_OF(run), x);
    return op_add(h);
}

int last(void) { return run(2); }
