/* SPDX-License-Identifier: GPL-3.0-or-later
 * Adapted from studio_x11.c. Observe actual pixels inside the GTK plugin window, including its toolbar offset.
 * This program never loads a plugin. Only --selftest works outside private Xvfb.
 */
#define _POSIX_C_SOURCE 200809L
#include "../readback.h"
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <X11/keysym.h>
#include <X11/extensions/XTest.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

typedef struct { XImage *image; int x, y, w, h; } View;

static unsigned long pixel(void *context, int x, int y) {
    View *v = context;
    return XGetPixel(v->image, v->x + x, v->y + y);
}

// GTK's toolbar may widen a resizable VST3 beyond its nominal 360px.
// Derive the client area from both complete 8x8 or 12x12 anchors.
typedef struct { int x0, y0, x1, y1, count; } Bounds;

static void extend(Bounds *b, int x, int y) {
    if (!b->count || x < b->x0) b->x0 = x;
    if (!b->count || x > b->x1) b->x1 = x;
    if (!b->count || y < b->y0) b->y0 = y;
    if (!b->count || y > b->y1) b->y1 = y;
    ++b->count;
}

static int locate(View *v, Frame *f, int diagnose) {
    XImage *im = v->image;
    Bounds a = {0}, b = {0}, bar = {0};
    for (int y = 0; y < im->height; ++y) {
        for (int x = 0; x < im->width; ++x) {
            unsigned long c = XGetPixel(im, x, y);
            if (c == 0xff00ff) extend(&a, x, y);
            if (c == 0x00ffff) extend(&b, x, y);
            if (c == 0x22dc92) extend(&bar, x, y);
        }
    }
    if (diagnose) {
        fprintf(stderr, "PIXELS GTK=%dx%d origin=%d,%d-%d,%d[%d] corner=%d,%d-%d,%d[%d] "
                        "meter=%d,%d-%d,%d[%d] center=%06lx\n",
                im->width, im->height, a.x0,a.y0,a.x1,a.y1,a.count, b.x0,b.y0,b.x1,b.y1,b.count,
                bar.x0,bar.y0,bar.x1,bar.y1,bar.count, XGetPixel(im, im->width/2, im->height/2));
    }
    const int widths[] = {360, 383, 540};
    for (int i = 0; i < 3; ++i) {
        int w = widths[i], h = w == 540 ? 324 : 216;
        int x = a.x0 - 4*w/360, y = a.y0 - 4*h/216;
        int n = (12*w/360 - 4*w/360) * (12*h/216 - 4*h/216);
        if (x < 0 || y < 0 || x+w > im->width || y+h > im->height ||
            a.count != n || b.count != n || a.x1 != x+12*w/360-1 || a.y1 != y+12*h/216-1 ||
            b.x0 != x+348*w/360 || b.y0 != y+204*h/216 ||
            b.x1 != x+356*w/360-1 || b.y1 != y+212*h/216-1) continue;
        *v = (View){im, x, y, w, h};
        *f = readback(pixel, v, w, h);
        return f->anchors;
    }
    return 0;
}

static int selftest(void) {
    static unsigned char data[640*480*4];
    XImage im = {.width=640, .height=480, .data=(char *)data, .format=ZPixmap,
                 .bitmap_unit=32, .bitmap_pad=32, .depth=24, .bits_per_pixel=32,
                 .bytes_per_line=640*4, .red_mask=0xff0000, .green_mask=0xff00, .blue_mask=0xff};
    View v = {.image=&im};
    Frame f;
    if (!XInitImage(&im) || locate(&v, &f, 0)) return 1;
    for (int k = 2; k <= 3; ++k) {
        memset(data, 0, sizeof data);
        int x = 17*k, y = 29*k;
        for (int i = 0; i < 4*k; ++i) for (int j = 0; j < 4*k; ++j) {
            XPutPixel(&im, x+2*k+i, y+2*k+j, 0xff00ff);
            XPutPixel(&im, x+174*k+i, y+102*k+j, 0x00ffff);
        }
        for (int i = 0; i < 68*k; ++i) XPutPixel(&im, x+22*k+i, y+99*k, 0x22dc92);
        for (int i = -2; i <= 2; ++i) for (int j = -2; j <= 2; ++j)
            XPutPixel(&im, x+37*k+i, y+32*k+j, 0xff264e);
        if (!locate(&v, &f, 0) || v.x != x || v.y != y || v.w != 180*k || v.h != 108*k ||
            f.bar != 68*k || !exact(f, 37*k, 32*k) || exact(f, 37*k+1, 32*k)) return 1;
        XPutPixel(&im, x+178*k-1, y+106*k-1, 0);
        if (locate(&v, &f, 0)) return 1;
    }
    memset(data, 0, sizeof data);
    for (int i = 0; i < 8; ++i) for (int j = 0; j < 8; ++j) {
        XPutPixel(&im, 4+i, 38+j, 0xff00ff);
        XPutPixel(&im, 370+i, 238+j, 0x00ffff);
    }
    if (!locate(&v, &f, 0) || v.w != 383 || v.x != 0 || v.y != 34) return 1;
    return 0;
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

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "--selftest")) return selftest();
    if (argc < 2 || !eq("LAB_CLICK_XVFB", "studio") || !eq("DISPLAY", ":3") ||
        !eq("HOME", "/profile") || !eq("WINEPREFIX", "/profile/wine") ||
        access("/profile/private-xvfb", F_OK) || !access("/dev/snd", F_OK) ||
        access("/tmp/.X11-unix/X3", F_OK)) return 2;
    Display *d = XOpenDisplay(":3");
    if (!d || DisplayWidth(d, 0) != 1920 || DisplayHeight(d, 0) != 1080) return 2;
    XSetErrorHandler(ignore_gone);
    Window root = DefaultRootWindow(d), child, parent, *children = NULL, gui = None;
    const char *op = argv[1];
    unsigned count;
    if (!XQueryTree(d, root, &child, &parent, &children, &count)) return 2;
    int x = 0, y = 0, w = 0, h = 0;
    for (unsigned i = 0; i < count; ++i) {
        Window win = children[i];
        XWindowAttributes attr;
        if (!XGetWindowAttributes(d, win, &attr) || attr.map_state != IsViewable) continue;
        char role[257];
        property(d, win, "WM_WINDOW_ROLE", role);
        if (strcmp(role, "plugin_ui") || attr.width < 360 || attr.height < 216) continue;
        if (gui) return 4;
        gui = win;
        w = attr.width;
        h = attr.height;
        if (!XTranslateCoordinates(d, win, root, 0, 0, &x, &y, &child)) return 3;
    }
    XFree(children);
    if (gui && !strcmp(op, "move")) {
        XMoveWindow(d, gui, x < 450 ? 684 : 143, y < 300 ? 389 : 171);
        XRaiseWindow(d, gui);
    } else if (gui && !strcmp(op, "raise")) {
        XRaiseWindow(d, gui);
    } else if (gui && x >= 0 && y >= 0 && x+w <= 1920 && y+h <= 1080) {
        XImage *image = XGetImage(d, root, x, y, w, h, AllPlanes, ZPixmap);
        if (!image || image->red_mask != 0xff0000 || image->green_mask != 0xff00 ||
            image->blue_mask != 0xff) return 3;
        View v = {.image=image};
        Frame f;
        int found = locate(&v, &f, !strcmp(op, "diagnose"));
        XDestroyImage(image);
        if (!strcmp(op, "diagnose")) return 0;
        if (!found) return 4;
        if (!strcmp(op, "sample")) {
            printf("%lu %d %d %d %d %d %d %d %d %d %d %d\n", gui, v.w, v.h, x, y, x+v.x, y+v.y,
                   f.bar, f.pulse, f.red, f.mx, f.my);
        } else if (!strcmp(op, "resize") && argc == 5) {
            // Operate on the verified GTK parent only. Include the measured toolbar.
            int target = atoi(argv[4]);
            if (gui != strtoul(argv[2], NULL, 10) || v.w != atoi(argv[3]) ||
                (v.w == 540 ? (target != 360 && target != 383) : target != 540)) return 4;
            int tw = w - v.w + target, th = h - v.h + (target == 540 ? 324 : 216);
            if (x + tw > 1920 || y + th > 1080) return 4;
            fprintf(stderr, "XResizeWindow GTK=%dx%d target=%dx%d editor_width=%d\n", w,h,tw,th,target);
            XResizeWindow(d, gui, tw, th);
            XRaiseWindow(d, gui);
        } else if (!strcmp(op, "click") && argc == 7) {
            // Refuse to send after a move or resize between sample and click.
            if (atoi(argv[2]) != x+v.x || atoi(argv[3]) != y+v.y || atoi(argv[4]) != v.w) return 4;
            int dx = atoi(argv[5]), dy = atoi(argv[6]);
            if (dx < 0 || dy < 0 || dx >= v.w || dy >= v.h) return 3;
            XTestFakeMotionEvent(d, 0, x+v.x+dx, y+v.y+dy, 20);
            XTestFakeButtonEvent(d, 1, True, 60);
            XTestFakeButtonEvent(d, 1, False, 60);
        } else return 3;
    } else return 4;
    XSync(d, False);
    XCloseDisplay(d);
    return 0;
}
