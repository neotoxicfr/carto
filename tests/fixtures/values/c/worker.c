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
