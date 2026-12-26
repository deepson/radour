// SPDX-License-Identifier: GPL-3.0-or-later
// Built and used only in the private Xvfb fixture.
#include <X11/Xlib.h>
#include <X11/keysym.h>
#include <X11/extensions/XTest.h>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <unistd.h>

static std::string prop (Display* d, Window w, const char* key) {
	unsigned char* bytes = nullptr;
	Atom type;
	int format;
	unsigned long n, remaining;
	XGetWindowProperty (d, w, XInternAtom (d, key, False), 0, 256, False, AnyPropertyType,
	                    &type, &format, &n, &remaining, &bytes);
	std::string s = bytes && format == 8 ? reinterpret_cast<char*> (bytes) : "";
	XFree (bytes);
	return s;
}

int main (int argc, char** argv) {
	if (argc < 2 || !getenv ("DAWLAB_LV2_SANDBOX") || access ("/work/Test/Test.ardour", F_OK) ||
	    !getenv ("DISPLAY") || std::string (getenv ("DISPLAY")) != ":235") return 2;
	Display* d = XOpenDisplay (":235");
	if (!d) return 2;
	XSetErrorHandler ([] (Display*, XErrorEvent*) { return 0; });
	Window root = DefaultRootWindow (d), parent, returned, *children = nullptr;
	unsigned n = 0;
	if (!XQueryTree (d, root, &returned, &parent, &children, &n)) return 2;
	std::string op = argv[1];
	Window app = None, target = None;
	for (unsigned i = 0; i < n; ++i) {
		Window w = children[i];
		XWindowAttributes attr {};
		if (!XGetWindowAttributes (d, w, &attr) || attr.map_state != IsViewable) continue;
		auto title = prop (d, w, "_NET_WM_NAME");
		auto role = prop (d, w, "WM_WINDOW_ROLE");
		if (title.find ("Test - ") != std::string::npos) app = w;
		if (role == "eq10q-editor" || role == "eq10q-generic") target = w;
		if (op == "list")
			printf ("%s\t%s\t%s\t%dx%d\n", role.c_str (), title.c_str (), prop (d, w, "WM_CLASS").c_str (),
			        attr.width, attr.height);
	}
	XFree (children);
	if ((op == "save" || op == "quit") && app) {
		XSetInputFocus (d, app, RevertToParent, CurrentTime);
		int i = 0;
		KeySym key = op == "save" ? XK_s : XK_q;
		for (KeySym k : {KeySym (XK_Control_L), key, key, KeySym (XK_Control_L)})
			XTestFakeKeyEvent (d, XKeysymToKeycode (d, k), i++ < 2, 20);
	} else if (op == "close" && target) {
		XEvent ev {};
		ev.xclient.type = ClientMessage;
		ev.xclient.window = target;
		ev.xclient.format = 32;
		ev.xclient.message_type = XInternAtom (d, "WM_PROTOCOLS", False);
		ev.xclient.data.l[0] = XInternAtom (d, "WM_DELETE_WINDOW", False);
		XSendEvent (d, target, False, NoEventMask, &ev);
	} else if (op == "click" && argc == 5 && target) {
		XRaiseWindow (d, target);
		int x, y;
		Window child;
		if (!XTranslateCoordinates (d, target, root, atoi (argv[2]), atoi (argv[3]), &x, &y, &child)) return 3;
		XTestFakeMotionEvent (d, -1, x, y, 20);
		XTestFakeButtonEvent (d, atoi (argv[4]), True, 50);
		XTestFakeButtonEvent (d, atoi (argv[4]), False, 50);
	} else if (op != "list") return 3;
	XSync (d, False);
	XCloseDisplay (d);
}
