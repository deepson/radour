// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <glibmm/main.h>
#include <ytkmm/socket.h>
#include <ydk/gdkx.h>

namespace DAWLab {

/* Yabridge subscribes to StructureNotify on the XID supplied to the
 * editor. Mapping an already positioned window need not produce a
 * ConfigureNotify. Send the actual root-relative geometry after GTK has
 * allocated and mapped it, without moving or resizing either window.
 * The UI destroys this trackable before closing the editor. All callbacks,
 * including the pending idle, use tracked member slots. */
class YabridgeGeometry : public sigc::trackable
{
public:
	enum Parent { VST2Plug, VST3Socket };

	YabridgeGeometry (Gtk::Socket& socket, Parent parent)
		: _socket (socket)
		, _parent (parent)
	{
		_socket.signal_map ().connect (sigc::mem_fun (*this, &YabridgeGeometry::mapped));
		_socket.signal_size_allocate ().connect (sigc::mem_fun (*this, &YabridgeGeometry::allocated));
		/* VSTPluginUI::configure_handler already forwards toplevel moves
		 * for VST2. VST3 also needs absolute updates after the first one. */
		Gtk::Widget* top = _socket.get_toplevel ();
		if (top && top->get_is_toplevel ()) {
			/* Hiding the editor can leave its socket mapped. */
			top->signal_map ().connect (sigc::mem_fun (*this, &YabridgeGeometry::mapped));
			if (parent == VST3Socket) {
				top->signal_configure_event ().connect (sigc::mem_fun (*this, &YabridgeGeometry::configured), false);
			}
		}
		queue ();
	}

private:
	void mapped ()
	{
		_last.window = None;
		queue ();
	}

	void allocated (Gtk::Allocation&) { queue (); }

	bool configured (GdkEventConfigure*)
	{
		queue ();
		return false;
	}

	void queue ()
	{
		if (_socket.get_mapped () && !_idle.connected ()) {
			_idle = Glib::signal_idle ().connect (sigc::mem_fun (*this, &YabridgeGeometry::send));
		}
	}

	bool send ()
	{
		Gtk::Widget* top = _socket.get_toplevel ();
		if (!_socket.get_mapped () || !top || !top->get_mapped ()) {
			return false;
		}
		/* Query the current window here. The plug can disappear between
		 * allocation and idle, including during editor teardown. */
		auto w = _parent == VST2Plug ? _socket.get_plug_window () : _socket.get_window ();
		if (!w || gdk_window_is_destroyed (w->gobj ())) {
			return false;
		}

		XEvent event = {};
		XConfigureEvent& c = event.xconfigure;
		c.type = ConfigureNotify;
		c.window = c.event = GDK_WINDOW_XWINDOW (w->gobj ());
		c.width  = _socket.get_allocation ().get_width ();
		c.height = _socket.get_allocation ().get_height ();
		Display* display = GDK_WINDOW_XDISPLAY (w->gobj ());
		Window root = RootWindowOfScreen (GDK_SCREEN_XSCREEN (gdk_drawable_get_screen (w->gobj ())));
		Window child;
		gdk_error_trap_push ();
		bool ok = XTranslateCoordinates (display, c.window, root, 0, 0, &c.x, &c.y, &child);
		if (gdk_error_trap_pop () || !ok) {
			return false;
		}
		if (c.window == _last.window && c.x == _last.x && c.y == _last.y &&
		    c.width == _last.width && c.height == _last.height) {
			return false;
		}

		gdk_error_trap_push ();
		ok = XSendEvent (display, c.window, False, StructureNotifyMask, &event);
		XSync (display, False);
		if (!gdk_error_trap_pop () && ok) {
			_last = c;
		}
		return false;
	}

	Gtk::Socket&     _socket;
	Parent const     _parent;
	XConfigureEvent  _last {};
	sigc::connection _idle;
};

} // namespace DAWLab
