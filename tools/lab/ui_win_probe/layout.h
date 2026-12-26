/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DAWLAB_UI_PROBE_LAYOUT
#define DAWLAB_UI_PROBE_LAYOUT

/* Half-open client coordinates. At 150% even the edge probes map exactly. */
enum { WIDTH = 360, HEIGHT = 216, LARGE_W = 540, LARGE_H = 324 };
enum { NONE = -1, QUARTER, HALF, THREE_QUARTERS, UNITY, RESIZE, ACTIONS };
typedef struct { int x0, y0, x1, y1; } Box;
typedef struct { int pressed, x, y; unsigned clicks; } Pointer;

static const Box buttons[ACTIONS] = {
    {24, 36, 124, 92}, {236, 36, 336, 92},
    {24, 124, 124, 180}, {236, 124, 336, 180},
    {136, 88, 224, 128}
};
static const Box origin = {4, 4, 12, 12}, corner = {348, 204, 356, 212};
static const Box meter = {44, 192, 316, 204}, pulse = {166, 44, 194, 68};

static inline Box scaled(Box b, int w, int h) {
    return (Box){b.x0 * w / WIDTH, b.y0 * h / HEIGHT,
                 b.x1 * w / WIDTH, b.y1 * h / HEIGHT};
}

static inline int hit(int x, int y, int w, int h) {
    if (w < 1 || h < 1 || w > 32767 || h > 32767 || x < 0 || y < 0 || x >= w || y >= h)
        return NONE;
    for (int i = 0; i < ACTIONS; ++i) {
        Box b = scaled(buttons[i], w, h);
        if (x >= b.x0 && x < b.x1 && y >= b.y0 && y < b.y1) return i;
    }
    return NONE;
}

static inline void cancel(Pointer *p) { p->pressed = NONE; }

static inline int release_button(Pointer *p, int x, int y, int w, int h) {
    int id = p->pressed;
    cancel(p);
    if (id == NONE || id != hit(x, y, w, h)) return NONE;
    if (id != RESIZE) {
        p->x = x;
        p->y = y;
        ++p->clicks;
    }
    return id;
}
#endif
