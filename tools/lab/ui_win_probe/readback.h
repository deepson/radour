/* SPDX-License-Identifier: GPL-3.0-or-later
 * XTest oracle, deliberately independent of the plugin's layout code. */
#ifndef DAWLAB_UI_PROBE_READBACK
#define DAWLAB_UI_PROBE_READBACK

typedef struct {
    int anchors, pulse, bar, red, mx, my;
} Frame;

typedef unsigned long (*ReadPixel)(void *, int, int);
static inline Frame readback(ReadPixel read_pixel, void *img, int width, int height) {
    Frame f = {0};
    int a = width == 540 ? 12 : 8;
    f.anchors = read_pixel(img, a, a) == 0xff00ff &&
                read_pixel(img, width - a, height - a) == 0x00ffff;
    f.pulse = read_pixel(img, width / 2, height / 4);
    for (int x = 0; x < width; ++x)
        if (read_pixel(img, x, height * 11 / 12) == 0x22dc92) ++f.bar;
    for (int y = 0; y < height; ++y)
        for (int x = 0; x < width; ++x)
            if (read_pixel(img, x, y) == 0xff264e) {
                f.mx += x;
                f.my += y;
                ++f.red;
            }
    if (f.red) { f.mx /= f.red; f.my /= f.red; }
    return f;
}

static inline int exact(Frame f, int x, int y) {
    return f.anchors && f.red == 25 && f.mx == x && f.my == y;
}
#endif
