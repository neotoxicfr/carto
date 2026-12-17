#include <stdio.h>

static int helper(int x) { return x * 2; }

#ifdef _WIN32
int open_device(const wchar_t *name) {
    if (!name)
        return -1;
#else
int open_device(const char *name) {
    if (!name || !*name)
        return -1;
#endif
    return helper(1);
}

int use_device(void) { return open_device(0); }

int wmain(void) { return use_device(); }
