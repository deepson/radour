/* SPDX-License-Identifier: GPL-3.0-or-later
 * Native unit tests only. No DLL, loader, display or Win32 emulation. */
#define PROBE_LOGIC_TEST
#include "probe.c"
#include "readback.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

static int opened, resize_ok, stage, gestures;
static float last;
static int editor_open(Instance *s, void *parent) {
    assert(s && parent);
    return !opened && (opened = 1);
}
static int editor_close(Instance *s) { assert(s); opened = 0; return 1; }
static void editor_idle(Instance *s) { assert(s); }

static intptr_t host(AEffect *fx, int32_t op, int32_t idx, intptr_t value, void *ptr, float arg) {
    if (op == audioMasterVersion) return 2400;
    assert(fx && !ptr);
    if (op == audioMasterSizeWindow) {
        EditorRect *r = NULL;
        assert(fx->dispatcher(fx, 13, 0, 0, &r, 0));
        assert(r->right == idx && r->bottom == value);
        return resize_ok;
    }
    assert(!idx && !value);
    switch (op) {
    case audioMasterBeginEdit: assert(stage == 0); stage = 1; break;
    case audioMasterAutomate:
        assert(stage == 1 && fx->getParameter(fx, 0) == arg);
        last = arg; stage = 2; break;
    case audioMasterEndEdit: assert(stage == 2); stage = 0; ++gestures; break;
    default: assert(0);
    }
    return 1;
}

static void geometry(int w, int h) {
    /* Independent reference in unscaled coordinates. Classify every
     * pixel, including each outermost edge and the one-pixel moat. */
    for (int y = -1; y <= h; ++y) {
        for (int x = -1; x <= w; ++x) {
            double u = x * 360. / w, v = y * 216. / h;
            int col = u >= 24 && u < 124 ? 0 : u >= 236 && u < 336 ? 1 : -1;
            int row = v >= 36 && v < 92 ? 0 : v >= 124 && v < 180 ? 1 : -1;
            int expected = col >= 0 && row >= 0 ? 2 * row + col :
                           u >= 136 && u < 224 && v >= 88 && v < 128 ? RESIZE : NONE;
            assert(hit(x, y, w, h) == expected);
        }
    }
    Pointer p = {.pressed = NONE};
    assert(release_button(&p, 60, 60, w, h) == NONE);
    p.pressed = QUARTER;
    assert(release_button(&p, w - 60, 60, w, h) == NONE);
    p.pressed = QUARTER;
    cancel(&p);
    assert(release_button(&p, 60, 60, w, h) == NONE && p.clicks == 0);
    p.pressed = QUARTER;
    assert(release_button(&p, 60, 60, w, h) == QUARTER && p.clicks == 1);
    assert(p.x == 60 && p.y == 60 && p.pressed == NONE);
}

typedef struct { int width, height, dx, dy, missing; } Model;

static unsigned long synthetic_pixel(void *src, int x, int y) {
    Model *m = src;
    assert(x >= 0 && x < m->width && y >= 0 && y < m->height);
    int a = m->width / 45;
    if (x == a && y == a && !m->missing) return 0xff00ff;
    if (x == m->width - a && y == m->height - a) return 0x00ffff;
    if (x == m->width/2 && y == m->height/4) return 0xffca30;
    if (y == m->height - m->height/12 && x >= 44 && x < 44 + 68 * m->width / 360) return 0x22dc92;
    if (x >= 72 + m->dx && x <= 76 + m->dx && y >= 62 + m->dy && y <= 66 + m->dy) return 0xff264e;
    return 0;
}

static void test_measurement(int w, int h) {
    Model m = {w, h, 0, 0, 0};
    Frame f = readback(synthetic_pixel, &m, w, h);
    assert(exact(f, 74, 64) && f.pulse == 0xffca30 && f.bar == (w == 360 ? 68 : 102));
    m.dx = 1;
    f = readback(synthetic_pixel, &m, w, h);
    assert(!exact(f, 74, 64) && f.mx == 75 && f.my == 64);
    m.dx = -13;
    m.dy = 17;
    f = readback(synthetic_pixel, &m, w, h);
    assert(!exact(f, 74, 64) && f.mx == 61 && f.my == 81);
    m.missing = 1;
    assert(!exact(readback(synthetic_pixel, &m, w, h), 61, 81));
}

#define CALL(op,i,v,p) fx->dispatcher(fx, op, i, v, p, 0)
int main(void) {
    test_measurement(360, 216);
    test_measurement(540, 324);
    geometry(360, 216);
    geometry(540, 324);
    assert(hit(0, 0, 0, 0) == NONE && hit(-1, -32768, 360, 216) == NONE);
    assert(!VSTPluginMain(NULL));
    AEffect *fx = VSTPluginMain(host);
    Instance *s = (Instance *)fx;
    assert(fx && fx->magic == 0x56737450 && fx->uniqueID == 0x4c436b31);
    assert(fx->flags == 49 && fx->numParams == 1 && fx->numInputs == 2 && fx->numOutputs == 2);
    assert(CALL(effOpen, 0, 0, NULL) && !CALL(effEditOpen, 0, 0, NULL));
    EditorRect *r = NULL;
    assert(CALL(13, 0, 0, &r) && !r->left && !r->top && r->right == 360 && r->bottom == 216);
    assert(!CALL(13, 0, 0, NULL));
    assert(CALL(14, 0, 0, &opened) && !CALL(14, 0, 0, &opened));
    assert(!activate(s, RESIZE) && r->right == 360 && r->bottom == 216);
    resize_ok = 1;
    assert(activate(s, RESIZE) && r->right == 540 && r->bottom == 324);
    assert(activate(s, RESIZE) && r->right == 360 && r->bottom == 216);
    assert(!activate(s, NONE) && !activate(s, ACTIONS) && !gestures);
    for (int i = 0; i < 4; ++i) {
        assert(activate(s, i) && last == (i + 1) * .25f && gestures == i + 1 && !stage);
    }
    assert(activate(s, HALF) && gestures == 5);
    float a[] = {1, -2}, b[] = {.25f, -.75f}, *stereo[] = {a, b};
    fx->processReplacing(fx, stereo, stereo, 2);
    assert(a[0] == .5f && a[1] == -1 && b[0] == .125f && b[1] == -.375f);
    assert(fx->getParameter(fx, 0) == .5f && !fx->getParameter(fx, 1));
    fx->setParameter(fx, 0, NAN);
    fx->setParameter(fx, 0, -1.0f);
    fx->setParameter(fx, 0, 1.01f);
    fx->setParameter(fx, 1, .9f);
    void *chunk = NULL;
    assert(CALL(23, 0, 0, &chunk) == 12 && chunk);
    State copy;
    memcpy(&copy, chunk, 12);
    assert(copy.bits == 0x3f000000u);
    assert(!CALL(23, 2, 0, &chunk) && !CALL(23, 0, 0, NULL));
    assert(CALL(15, 0, 0, NULL) && !opened && get(fx, 0) == .5f);
    assert(CALL(1, 0, 0, NULL));
    fx = VSTPluginMain(host);
    assert(get(fx, 0) == 1 && !CALL(24, 0, 11, &copy) && !CALL(24, 0, 13, &copy));
    assert(!CALL(24, 2, 12, &copy) && !CALL(24, 0, 12, NULL));
    for (int i = 0; i < 12; ++i) {
        State bad = copy;
        ((unsigned char *)&bad)[i] ^= 1;
        assert(!CALL(24, 0, 12, &bad));
    }
    uint32_t invalid[] = {0x7fc00000, 0x7f800000, 0xbf800000, 0x3f800001};
    for (unsigned i = 0; i < sizeof(invalid)/sizeof(*invalid); ++i) {
        State bad = {copy.tag, invalid[i], ~invalid[i]};
        assert(!CALL(24, 1, 12, &bad));
    }
    assert(get(fx, 0) == 1 && CALL(24, 1, 12, &copy) == 1 && get(fx, 0) == .5f);
    assert(gestures == 5 && !stage);
    AEffect *others[15];
    for (int i = 0; i < 15; ++i) {
        others[i] = VSTPluginMain(host);
        assert(others[i] && get(others[i], 0) == 1);
    }
    assert(!VSTPluginMain(host));
    for (int i = 0; i < 15; ++i) others[i]->dispatcher(others[i], 1, 0, 0, NULL, 0);
    assert(CALL(1, 0, 0, NULL));
    puts("PASS native logic: pixel readback, hit maps, capture, resize, gestures, DSP, chunk validation, instance isolation");
}
