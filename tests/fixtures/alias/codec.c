#include "host.h"
static void av1_init(int c) { (void)c; }
static void vp9_init(int c) { (void)c; }
static void h264_init(int c) { (void)c; }
#define FAMILY(C, tag)        \
    OVR(C "x", tag##_init);   \
    OVR(C "y", tag##_init)
FAMILY("Av1", av1);
FAMILY("Vp9", vp9);
#undef FAMILY
OVR("h", h264_init);
