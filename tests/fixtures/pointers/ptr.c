static int on_read(int x) { return x; }
static int on_write(int x) { return -x; }
typedef int (*op)(int);

op pick(int w) {
    op f = on_read;
    if (w)
        return on_write;
    return f;
}
