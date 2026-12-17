#include <jni.h>
JNIEXPORT void JNICALL Java_com_x_Engine_init(void *env) { (void)env; }
static int registered(int a) { return a; }
int reg(const char *n, void *f);
void setup(void) { reg("r", (void *)(unsigned long)registered); }
