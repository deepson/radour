/* SPDX-License-Identifier: GPL-3.0-or-later
 * Optional integration host for the integrator's private Xvfb only.
 * build.py compiles this file but never invokes this program.
 */
#define _POSIX_C_SOURCE 200809L
#include "ardour/vestige/vestige.h"
#include "readback.h"
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/extensions/XTest.h>
#include <dlfcn.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static Display *display;
static Window parent, root;
static AEffect *fx;
static int px = 0, py = 0, width = 360, height = 216;
static _Atomic int request, edits, stage, invalid;
static _Atomic float automated;
static const char *phase = "init";

static void check(int ok, const char *why) {
    if (!ok) {
        fprintf(stderr, "FAIL %s: %s\n", phase, why);
        exit(1);
    }
}

/* No Xlib calls on a bridge callback thread. Apply requested sizes in pump(). */
static intptr_t host(AEffect *plugin, int32_t op, int32_t i, intptr_t v, void *p, float arg) {
    (void)plugin;
    switch (op) {
    case audioMasterVersion: return 2400;
    case audioMasterGetSampleRate: return 48000;
    case audioMasterGetBlockSize: return 128;
    case audioMasterGetVendorString: if (p) strcpy(p, "DAW Lab"); return !!p;
    case audioMasterGetProductString: if (p) strcpy(p, "Lab XTest"); return !!p;
    case audioMasterCanDo: return p && !strcmp(p, "sizeWindow");
    case audioMasterSizeWindow:
        if (!((i == 360 && v == 216) || (i == 540 && v == 324))) return 0;
        request = i;
        return 1;
    case audioMasterBeginEdit:
        if (i || stage != 0) invalid = 1;
        stage = 1;
        return 1;
    case audioMasterAutomate:
        if (i || stage != 1) invalid = 1;
        automated = arg;
        stage = 2;
        return 1;
    case audioMasterEndEdit:
        if (i || stage != 2) invalid = 1;
        stage = 0;
        ++edits;
        return 1;
    default: return 0;
    }
}

static intptr_t call(int op, intptr_t value, void *ptr) {
    return fx->dispatcher(fx, op, 0, value, ptr, 0);
}

static void pump(void) {
    int w = atomic_exchange(&request, 0);
    if (w) {
        width = w;
        height = w == 360 ? 216 : 324;
        XResizeWindow(display, parent, width, height);
    }
    XSync(display, False);
    while (XPending(display)) {
        XEvent event;
        XNextEvent(display, &event);
    }
    call(effEditIdle, 0, NULL);
    nanosleep(&(struct timespec){0, 12000000}, NULL);
    check(!invalid, "unexpected automation callback order");
}

static void settle(int cycles) {
    for (int i = 0; i < cycles; ++i) pump();
}

static unsigned long pixel(void *image, int x, int y) {
    return XGetPixel((XImage *)image, x, y);
}

static Frame sample(void) {
    XImage *img = XGetImage(display, root, px, py, width, height, AllPlanes, ZPixmap);
    check(img && img->red_mask == 0xff0000 && img->green_mask == 0xff00 && img->blue_mask == 0xff,
          "require 24-bit TrueColor");
    Frame f = readback(pixel, img, width, height);
    XDestroyImage(img);
    return f;
}

static Frame ready(int w, float gain) {
    Frame f = {0};
    for (int i = 0; i < 160; ++i) {
        pump();
        if (width != w) continue;
        f = sample();
        if (f.anchors && f.bar == (int)((w == 360 ? 272 : 408) * gain + .5f) &&
            fx->getParameter(fx, 0) == gain) return f;
    }
    fprintf(stderr, "size=%dx%d anchors=%d bar=%d gain=%g\n", width, height,
            f.anchors, f.bar, fx->getParameter(fx, 0));
    check(0, "missing anchors, unexpected zoom or meter");
    return f;
}

static void mouse(int x, int y, int end_x, int end_y, unsigned button) {
    check(XTestFakeMotionEvent(display, 0, px + x, py + y, 0), "move");
    settle(3);
    check(XTestFakeButtonEvent(display, button, True, 0), "press");
    settle(3);
    check(XTestFakeMotionEvent(display, 0, px + end_x, py + end_y, 0), "drag");
    settle(3);
    check(XTestFakeButtonEvent(display, button, False, 0), "release");
    settle(10);
}

static void click(int x, int y, float gain) {
    int n = edits;
    Frame before = sample();
    mouse(x, y, x, y, 1);
    Frame after = sample();
    printf("%s parent=%d,%d size=%dx%d sent=%d,%d received=%d,%d dx=%d dy=%d pixels=%d gain=%g edits=%d\n",
           phase, px, py, width, height, x, y, after.mx, after.my, after.mx - x, after.my - y,
           after.red, fx->getParameter(fx, 0), edits - n);
    check(exact(after, x, y), "offset or missing marker");
    check(after.pulse != before.pulse && edits == n + 1 && !stage && automated == gain, "gesture");
    ready(width, gain);
}

static void negative(int x, int y, int end_x, int end_y, int button) {
    Frame before = sample();
    int n = edits, w = width;
    float gain = fx->getParameter(fx, 0);
    mouse(x, y, end_x, end_y, button);
    Frame after = ready(w, gain);
    check(n == edits && !stage && before.pulse == after.pulse && before.red == after.red &&
          before.mx == after.mx && before.my == after.my, "negative control activated");
}

static void zoom(int w) {
    int n = edits;
    float gain = fx->getParameter(fx, 0);
    mouse(width/2, height/2, width/2, height/2, 1);
    ready(w, gain);
    int16_t *rect = NULL;
    check(call(effEditGetRect, 0, &rect) && rect && rect[3] == w && rect[2] == height &&
          edits == n, "resize changed gain or returned the wrong rectangle");
}

static int env_is(const char *k, const char *v) {
    const char *p = getenv(k);
    return p && !strcmp(p, v);
}

int main(void) {
    check(env_is("DISPLAY", ":3") && env_is("HOME", "/profile") &&
          env_is("WINEPREFIX", "/profile/wine") && env_is("LAB_CLICK_XVFB", "private") &&
          !access("/profile/private-xvfb", F_OK) && access("/dev/snd", F_OK) &&
          !access("/tmp/.X11-unix/X3", F_OK), "private Xvfb only");
    setvbuf(stdout, NULL, _IOLBF, 0);
    check(XInitThreads(), "XInitThreads");
    display = XOpenDisplay(":3");
    check(display && DefaultScreen(display) == 0 && DisplayWidth(display, 0) >= 1280 &&
          DisplayHeight(display, 0) >= 720, "private display");
    int a, b, c, d;
    check(XTestQueryExtension(display, &a, &b, &c, &d), "XTest");
    root = DefaultRootWindow(display);
    if (!env_is("LAB_OPEN", "origin")) { px = 81; py = 93; }
    parent = XCreateSimpleWindow(display, root, px, py, width, height, 0, 0, 0);
    XMapRaised(display, parent);
    XSync(display, False);
    void *lib = dlopen("/probe/wrappers/ClickProbe.so", RTLD_NOW | RTLD_LOCAL);
    if (!lib) { fprintf(stderr, "%s\n", dlerror()); return 1; }
    AEffect *(*entry)(audioMasterCallback) = dlsym(lib, "VSTPluginMain");
    check(entry && (fx = entry(host)) && fx->magic == kEffectMagic &&
          fx->uniqueID == 0x4c436b31 && (fx->flags & 33) == 33, "wrong fixture");
    call(effOpen, 0, NULL);
    fx->dispatcher(fx, effSetSampleRate, 0, 0, NULL, 48000);
    call(effSetBlockSize, 128, NULL);
    call(effEditOpen, (intptr_t)display, (void *)(uintptr_t)parent);
    ready(360, 1);
    /* Wine can paint into the guest before its X11 parent has settled.
     * Match the same 320 ms post-map interval as the direct VST control. */
    settle(27);
    if (env_is("LAB_OPEN", "notify")) {
        XEvent e = {0};
        e.xconfigure.type = ConfigureNotify;
        e.xconfigure.display = display;
        e.xconfigure.event = e.xconfigure.window = parent;
        e.xconfigure.x = px; e.xconfigure.y = py;
        e.xconfigure.width = width; e.xconfigure.height = height;
        XSendEvent(display, parent, False, StructureNotifyMask, &e);
        settle(12);
    } else if (env_is("LAB_OPEN", "move")) {
        XMoveWindow(display, parent, px + 1, py);
        XMoveWindow(display, parent, px, py);
        settle(12);
    }
    click(74, 64, .25f);
    click(74, 64, .25f);
    negative(180, 70, 180, 70, 1);
    negative(74, 64, 286, 64, 1);
    negative(286, 64, 286, 64, 3);

    phase = "move";
    px = 411; py = 246;
    XMoveWindow(display, parent, px, py);
    ready(360, .25f);
    settle(27);
    click(286, 64, .5f);
    negative(124, 64, 124, 64, 1);
    click(123, 64, .25f);
    phase = "150%";
    zoom(540);
    settle(27);
    click(111, 228, .75f);
    negative(186, 96, 186, 96, 1);
    void *chunk = NULL;
    unsigned char state[12];
    check(call(23, 0, &chunk) == 12 && chunk, "save");
    memcpy(state, chunk, 12);
    phase = "move-150%";
    px = 157; py = 151;
    XMoveWindow(display, parent, px, py);
    ready(540, .75f);
    settle(27);
    click(429, 228, 1);
    phase = "restore";
    zoom(360);
    call(24, 12, state);
    ready(360, .75f);
    settle(27);
    click(74, 152, .75f);
    call(effEditClose, 0, NULL);
    call(effClose, 0, NULL);
    XDestroyWindow(display, parent);
    XCloseDisplay(display);
    puts("PASS private XTest: move, zoom, exact hit coordinates, controls and restored gain");
    return 0;
}
