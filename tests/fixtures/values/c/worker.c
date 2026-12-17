static int worker(void *arg) {
    return 0;
}

int start_worker(void) {
    int count = 3;
    return spawn(worker, count);
}

static void on_read(void) {}

struct ops {
    void (*read)(void);
};

struct ops table = {on_read};

enum fault { NONE, SYNC };
#define LIMIT 4

static int refuse(int f) { return f == SYNC; }

int io_sync(void) {
    return refuse(SYNC) + spawn(worker, LIMIT);
}
