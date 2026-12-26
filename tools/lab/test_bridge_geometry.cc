// SPDX-License-Identifier: GPL-2.0-or-later
// A second X connection stands in for yabridge. No plugin or Wine process.
#include <cassert>
#include <cstdio>
#include <ytkmm/box.h>
#include <ytkmm/main.h>
#include <ytkmm/window.h>
#include "lab_yabridge_geometry.h"

using Geometry = DAWLab::YabridgeGeometry;

static void pump ()
{
	for (int i = 0; i < 8; ++i) {
		gdk_display_sync (gdk_display_get_default ());
		for (int j = 0; j < 256 && Gtk::Main::events_pending (); ++j) {
			Gtk::Main::iteration (false);
		}
	}
}

static void inspect (Display* d, Window id, bool expected, int x, int w, int h)
{
	pump ();
	XSync (d, False);
	XEvent ev;
	XConfigureEvent last {};
	int count = 0;
	while (XPending (d)) {
		XNextEvent (d, &ev);
		if (ev.type == ConfigureNotify && ev.xconfigure.send_event) {
			last = ev.xconfigure;
			assert (last.window == id && last.event == id);
			++count;
		}
	}
	if (!expected) {
		assert (count == 0);
		return;
	}
	int rx, ry;
	Window child;
	XWindowAttributes attr {};
	assert (XGetWindowAttributes (d, id, &attr) && attr.map_state == IsViewable);
	assert (XTranslateCoordinates (d, id, DefaultRootWindow (d), 0, 0, &rx, &ry, &child));
	printf ("XID=%lu synthetic=%d event=%d,%d %dx%d real=%d,%d %dx%d\n",
	        id, count, last.x, last.y, last.width, last.height, rx, ry, attr.width, attr.height);
	assert (count == 1 && rx == x && ry == 93 + 38 && last.x == rx && last.y == ry);
	assert (last.width == w && last.height == h && attr.width == w && attr.height == h);
}

static void check (Display* d, Geometry::Parent kind)
{
	Gtk::Window top;
	Gtk::VBox box;
	Gtk::HBox toolbar;
	Gtk::Socket socket;
	top.add (box);
	box.pack_start (toolbar, false, false);
	toolbar.set_size_request (10, 38);
	box.pack_start (socket);
	socket.set_size_request (360, 216);
	top.move (81, 93);

	Window id;
	if (kind == Geometry::VST2Plug) {
		id = XCreateSimpleWindow (d, DefaultRootWindow (d), 0, 0, 360, 216, 0, 0, 0);
		XMapWindow (d, id);
		XSync (d, False);
		socket.add_id (id);
	} else {
		id = socket.get_id ();
		gdk_display_sync (gdk_display_get_default ());
	}
	XSelectInput (d, id, StructureNotifyMask);
	XSync (d, False);
	{
		Geometry sync (socket, kind);
		inspect (d, id, false, 0, 0, 0);
		top.show_all ();
		inspect (d, id, true, 81, 360, 216);
		socket.queue_resize ();
		inspect (d, id, false, 0, 0, 0);
		socket.set_size_request (540, 324);
		inspect (d, id, true, 81, 540, 324);
		if (kind == Geometry::VST3Socket) {
			top.move (411, 93);
			inspect (d, id, true, 411, 540, 324);
		}
		top.hide ();
		inspect (d, id, false, 0, 0, 0);
		top.show ();
		inspect (d, id, true, kind == Geometry::VST3Socket ? 411 : 81, 540, 324);
	}
	{
		Geometry cancelled (socket, kind); // destroyed before its pending idle
	}
	top.move (201, 93);
	inspect (d, id, false, 0, 0, 0);
}

int main (int argc, char** argv)
{
	setvbuf (stdout, nullptr, _IOLBF, 0);
	Gtk::Main gtk (argc, argv);
	Display* d = XOpenDisplay (nullptr);
	assert (d);
	check (d, Geometry::VST2Plug);
	check (d, Geometry::VST3Socket);
	XCloseDisplay (d);
	puts ("PASS VST2/VST3 mapped XIDs, root coordinates, resize, VST3 move, remap and teardown");
}
