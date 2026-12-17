#define CALL(fn) alt_call(#fn)
int alt_call(const char *n) { return n[0]; }
int alt(void) { return CALL(x); }
