/* SPDX-License-Identifier: GPL-3.0-or-later
 * Observe actual pixels inside the GTK plugin window, including its toolbar offset.
 * This program never loads a plugin. Only --selftest works outside private Xvfb.
 */
#define _POSIX_C_SOURCE 200809L
#include "readback.h"
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/keysym.h>
#include <X11/extensions/XTest.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

enum { WIDTH = 360, HEIGHT = 216 };
typedef struct { XImage *image; int x, y; } View;

static unsigned long pixel(void *context, int x, int y) {
    View *v = context;
    return XGetPixel(v->image, v->x + x, v->y + y);
}

static int locate(View *v, Frame *f) {
    XImage *im = v->image;
    for (int y = 0; y + HEIGHT <= im->height; ++y) {
        for (int x = 0; x + WIDTH <= im->width; ++x) {
            if (XGetPixel(im, x+4, y+4) != 0xff00ff ||
                XGetPixel(im, x+11, y+11) != 0xff00ff ||
                XGetPixel(im, x+348, y+204) != 0x00ffff ||
                XGetPixel(im, x+355, y+211) != 0x00ffff) continue;
            v->x = x;
            v->y = y;
            *f = readback(pixel, v, WIDTH, HEIGHT);
            return f->anchors;
        }
    }
    return 0;
}

static int selftest(void) {
    unsigned char data[480*300*4] = {0};
    XImage im = {.width=480, .height=300, .data=(char *)data, .format=ZPixmap,
                 .bitmap_unit=32, .bitmap_pad=32, .depth=24, .bits_per_pixel=32,
                 .bytes_per_line=480*4, .red_mask=0xff0000, .green_mask=0xff00, .blue_mask=0xff};
    View v = {&im, 0, 0};
    Frame f;
    if (!XInitImage(&im) || locate(&v, &f)) return 1;
    int x = 57, y = 79;
    for (int i = 0; i < 8; ++i) for (int j = 0; j < 8; ++j) {
        XPutPixel(&im, x+4+i, y+4+j, 0xff00ff);
        XPutPixel(&im, x+348+i, y+204+j, 0x00ffff);
    }
    for (int i = 0; i < 136; ++i) XPutPixel(&im, x+44+i, y+198, 0x22dc92);
    for (int i = -2; i <= 2; ++i) for (int j = -2; j <= 2; ++j)
        XPutPixel(&im, x+74+i, y+64+j, 0xff264e);
    if (!locate(&v, &f) || v.x != x || v.y != y || f.bar != 136 ||
        !exact(f, 74, 64) || exact(f, 75, 64)) return 1;
    XPutPixel(&im, x+355, y+211, 0);
    return locate(&v, &f);
}

static int eq(const char *key, const char *value) {
    return getenv(key) && !strcmp(getenv(key), value);
}

static int ignore_gone(Display *d, XErrorEvent *e) {
    (void)d;
    if (e->error_code != BadWindow && e->error_code != BadMatch) exit(3);
    return 0;
}

static void property(Display *d, Window w, const char *key, char result[257]) {
    Atom type;
    int format;
    unsigned long count, remaining;
    unsigned char *p = NULL;
    XGetWindowProperty(d, w, XInternAtom(d, key, False), 0, 64, False, AnyPropertyType,
                       &type, &format, &count, &remaining, &p);
    snprintf(result, 257, "%s", p && format == 8 ? (char *)p : "");
    XFree(p);
}

static void key(Display *d, KeySym sym, int delay) {
    KeyCode code = XKeysymToKeycode(d, sym);
    XTestFakeKeyEvent(d, code, True, delay);
    XTestFakeKeyEvent(d, code, False, 20);
}

static void press(Display *d, Window w, int x, int y) {
    Window child;
    if (!XTranslateCoordinates(d, w, DefaultRootWindow(d), x, y, &x, &y, &child)) exit(3);
    XTestFakeMotionEvent(d, 0, x, y, 35);
    XTestFakeButtonEvent(d, 1, True, 60);
    XTestFakeButtonEvent(d, 1, False, 55);
}

/* X selection access only on the already-verified private display. The GTK
 * button is disabled until the asynchronous snapshot has been rendered. */
static int copy_json(Display *d, Window inspector) {
    Atom clipboard = XInternAtom(d, "CLIPBOARD", False);
    Atom utf8 = XInternAtom(d, "UTF8_STRING", False);
    Atom result = XInternAtom(d, "LAB_RT_JSON", False);
    XWindowAttributes attr;
    if (!XGetWindowAttributes(d, inspector, &attr)) return 4;
    Window receiver = XCreateSimpleWindow(d, DefaultRootWindow(d), 0, 0, 1, 1, 0, 0, 0);
    XRaiseWindow(d, inspector);
    press(d, inspector, 61, attr.height - 22);
    XSync(d, False);
    nanosleep(&(struct timespec){0, 120000000}, NULL);
    XConvertSelection(d, clipboard, utf8, result, receiver, CurrentTime);
    XFlush(d);
    for (unsigned i = 0; i < 50; ++i) {
        XEvent event;
        if (!XCheckTypedWindowEvent(d, receiver, SelectionNotify, &event)) {
            nanosleep(&(struct timespec){0, 10000000}, NULL);
            continue;
        }
        Atom type;
        int format;
        unsigned long bytes, left;
        unsigned char *data = NULL;
        if (event.xselection.property != result ||
            XGetWindowProperty(d, receiver, result, 0, 16384, True, utf8,
                               &type, &format, &bytes, &left, &data) != Success) return 4;
        int valid = type == utf8 && format == 8 && !left && bytes > 2 && data && data[0] == '{';
        if (valid) fwrite(data, 1, bytes, stdout);
        XFree(data);
        return valid ? 0 : 4;
    }
    return 4;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "--selftest")) return selftest();
    if (argc < 2 || !eq("LAB_CLICK_XVFB", "studio") || !eq("DISPLAY", ":3") ||
        !eq("HOME", "/profile") || !eq("WINEPREFIX", "/profile/wine") ||
        access("/profile/private-xvfb", F_OK) || !access("/dev/snd", F_OK) ||
        access("/tmp/.X11-unix/X3", F_OK)) return 2;
    Display *d = XOpenDisplay(":3");
    if (!d || DisplayWidth(d, 0) != 1920 || DisplayHeight(d, 0) != 1080) return 2;
    XSetErrorHandler(ignore_gone);
    Window root = DefaultRootWindow(d), child, parent, *children = NULL, gui = None, app = None;
    Window hosts = None, inspector = None;
    const char *op = argv[1];
    unsigned count;
    if (!XQueryTree(d, root, &child, &parent, &children, &count)) return 2;
    int x = 0, y = 0, w = 0, h = 0;
    for (unsigned i = 0; i < count; ++i) {
        Window win = children[i];
        XWindowAttributes attr;
        if (!XGetWindowAttributes(d, win, &attr) || attr.map_state != IsViewable) continue;
        char role[257], title[257];
        property(d, win, "WM_WINDOW_ROLE", role);
        property(d, win, "_NET_WM_NAME", title);
        if (!strcmp(op, "list"))
            printf("WINDOW %lx %d,%d %dx%d [%s] %s\n", win, attr.x, attr.y, attr.width, attr.height, role, title);
        if (strstr(title, "Test - ") && attr.width > 700) app = win;
        if (!strcmp(title, "Запуск плагинов")) hosts = win;
        if (!strcmp(title, "Звук и работа в реальном времени")) inspector = win;
        if (strcmp(role, "plugin_ui") || attr.width < WIDTH || attr.height < HEIGHT) continue;
        if (gui) return 4;
        gui = win;
        w = attr.width;
        h = attr.height;
        if (!XTranslateCoordinates(d, win, root, 0, 0, &x, &y, &child)) return 3;
    }
    XFree(children);
    if (!strcmp(op, "list")) return 0;
    if (!strncmp(op, "rt-", 3) && eq("LAB_RT_SNAPSHOT", "1")) {
        if (!strcmp(op, "rt-hosts") && app) {
            XRaiseWindow(d, app);
            XSetInputFocus(d, app, RevertToParent, CurrentTime);
            press(d, app, 325, 12);
            key(d, XK_End, 250);
            for (int i = 0; i < 10; ++i) key(d, XK_Up, 25);
            key(d, XK_Return, 40);
        } else if (!strcmp(op, "rt-open") && hosts) {
            XSetInputFocus(d, hosts, RevertToParent, CurrentTime);
            KeyCode alt = XKeysymToKeycode(d, XK_Alt_L);
            XTestFakeKeyEvent(d, alt, True, 50);
            key(d, XK_r, 40);
            XTestFakeKeyEvent(d, alt, False, 30);
        } else if (!strcmp(op, "rt-copy") && inspector) {
            int code = copy_json(d, inspector);
            XCloseDisplay(d);
            return code;
        } else if (!strcmp(op, "rt-close") && (inspector || hosts)) {
            XSetInputFocus(d, inspector ? inspector : hosts, RevertToParent, CurrentTime);
            key(d, XK_Escape, 50);
        } else return 4;
    } else if (!strcmp(op, "save") || !strcmp(op, "quit")) {
        if (!app) return 4;
        XSetInputFocus(d, app, RevertToParent, CurrentTime);
        KeyCode ctrl = XKeysymToKeycode(d, XK_Control_L);
        KeyCode key = XKeysymToKeycode(d, !strcmp(op, "save") ? XK_s : XK_q);
        XTestFakeKeyEvent(d, ctrl, True, 30);
        XTestFakeKeyEvent(d, key, True, 30);
        XTestFakeKeyEvent(d, key, False, 30);
        XTestFakeKeyEvent(d, ctrl, False, 30);
    } else if (gui && !strcmp(op, "move")) {
        XMoveWindow(d, gui, x < 450 ? 684 : 143, y < 300 ? 389 : 171);
        XRaiseWindow(d, gui);
    } else if (gui && !strcmp(op, "raise")) {
        XRaiseWindow(d, gui);
    } else if (gui && x >= 0 && y >= 0 && x+w <= 1920 && y+h <= 1080) {
        XImage *image = XGetImage(d, root, x, y, w, h, AllPlanes, ZPixmap);
        if (!image || image->red_mask != 0xff0000 || image->green_mask != 0xff00 ||
            image->blue_mask != 0xff) return 3;
        View v = {image, 0, 0};
        Frame f;
        int found = locate(&v, &f);
        XDestroyImage(image);
        if (!found) return 4;
        if (!strcmp(op, "sample")) {
            printf("%lu %d %d %d %d %d %d %d %d %d\n", gui, x, y, x+v.x, y+v.y,
                   f.bar, f.pulse, f.red, f.mx, f.my);
        } else if (!strcmp(op, "click") && argc == 4) {
            int dx = atoi(argv[2]), dy = atoi(argv[3]);
            if (dx < 0 || dy < 0 || dx >= WIDTH || dy >= HEIGHT) return 3;
            XTestFakeMotionEvent(d, 0, x+v.x+dx, y+v.y+dy, 20);
            XTestFakeButtonEvent(d, 1, True, 60);
            XTestFakeButtonEvent(d, 1, False, 60);
        } else return 3;
    } else return 4;
    XSync(d, False);
    XCloseDisplay(d);
    return 0;
}
