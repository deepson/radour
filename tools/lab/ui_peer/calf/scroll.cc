// SPDX-License-Identifier: GPL-3.0-or-later
// Private Xvfb fixture. Send a scroll event to the actual Calf knob.
#include "wire.h"
#include <X11/Xlib.h>
#include <X11/extensions/XTest.h>
#include <cassert>
#include <string>

using namespace calf_ui;

static void protocol () {
	assert (valid (threshold, .125f, true) && valid (6, 1, false));
	assert (!valid (6, 1, true) && !valid (4, .5f, true) && !valid (threshold, NAN, true));
	assert (!valid (threshold, 0, true) && !valid (threshold, 1.1f, true) && !valid (end, 1, true));
	int fd[2];
	assert (!socketpair (AF_UNIX, SOCK_SEQPACKET, 0, fd));
	Frame f, packet;
	f.set (threshold, .25f);
	assert (f.send_to (fd[0]) && packet.read_from (fd[1], true) == 1 && packet.value[threshold] == .25f);
	f.set (8, .25f);
	assert (f.send_to (fd[0]) && packet.read_from (fd[1], true) == -1);
	f.mask = 1u << 31;
	assert (f.send_to (fd[0]) && packet.read_from (fd[1], false) == -1);
	f.op = Op::closed;
	assert (f.send_to (fd[0]) && packet.read_from (fd[1], true) == -1);
	assert (send (fd[0], &f, 4, 0) == 4 && packet.read_from (fd[1], false) == -1);
	close (fd[0]);
	assert (packet.read_from (fd[1], false) == -1);
	close (fd[1]);
}

int main (int argc, char** argv) {
	if (argc == 1) { protocol (); return 0; }
	if (argc != 5 || !getenv ("DAWLAB_LV2_SANDBOX") || access ("/work/Test/Test.ardour", F_OK) ||
	    !getenv ("DISPLAY") || strcmp (getenv ("DISPLAY"), ":235")) return 2;
	Display* d = XOpenDisplay (":235");
	if (!d) return 2;
	Window w = strtoul (argv[1], nullptr, 10);
	int dx = atoi (argv[2]), dy = atoi (argv[3]), button = atoi (argv[4]);
	XWindowAttributes attr {};
	if (!XGetWindowAttributes (d, w, &attr) || attr.map_state != IsViewable) return 3;
	if (!button) {
		XEvent ev {};
		ev.xclient.type = ClientMessage;
		ev.xclient.window = w;
		ev.xclient.format = 32;
		ev.xclient.message_type = XInternAtom (d, "WM_PROTOCOLS", False);
		ev.xclient.data.l[0] = XInternAtom (d, "WM_DELETE_WINDOW", False);
		XSendEvent (d, w, False, NoEventMask, &ev);
	} else {
		if ((button != 4 && button != 5) || dx < 0 || dy < 0 || dx >= attr.width || dy >= attr.height) return 4;
		XRaiseWindow (d, w);
		int x, y;
		Window child;
		if (!XTranslateCoordinates (d, w, DefaultRootWindow (d), dx, dy, &x, &y, &child)) return 3;
		XTestFakeMotionEvent (d, -1, x, y, 20);
		XTestFakeButtonEvent (d, button, True, 50);
		XTestFakeButtonEvent (d, button, False, 50);
	}
	XSync (d, False);
	XCloseDisplay (d);
}
