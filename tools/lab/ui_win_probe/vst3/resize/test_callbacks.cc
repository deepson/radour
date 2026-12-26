// SPDX-License-Identifier: GPL-2.0-or-later
// Exercise the patched methods themselves with GLib's real idle queue, no X11.
#include <glibmm/main.h>
#include <sigc++/sigc++.h>
#include <cassert>
#include <functional>
#include "pbd/unwind.h"
#include "vst3_resize_target.h"

namespace Gtk {
struct Allocation {
	int w = 383, h = 216;
	int get_width () const { return w; }
	int get_height () const { return h; }
};
struct Widget {
	Widget* parent = nullptr;
	Allocation size;
	bool mapped = true;
	int gtk_calls = 0, gdk_calls = 0, queue = 0;
	Allocation get_allocation () const { return size; }
	void queue_resize () { ++queue; }
	Widget* get_toplevel () { return parent; }
	bool get_mapped () { return mapped; }
	Widget* gobj () { return this; }
	void resize (int w, int h) { size = {w,h}; ++gdk_calls; }
};
}
#define GTK_WIDGET(w) (w)
#define GTK_IS_WINDOW(w) (true)
#define GTK_WINDOW(w) (w)
bool gtk_widget_translate_coordinates (Gtk::Widget*, Gtk::Widget*, int, int, int* x, int* y)
{
	*x = 0;
	*y = 34;
	return true;
}
void gtk_window_resize (Gtk::Widget* window, int w, int h)
{
	++window->gtk_calls;
	window->size = {w, h};
}
using tresult = int;
constexpr int kResultOk = 0, kResultTrue = 0;
struct ViewRect { int left = 0, top = 0, right = 383, bottom = 216; };
struct IPlugView {
	ViewRect rect;
	bool resizable = true;
	int allocations = 0;
	std::function<void ()> query, echo;
	int getSize (ViewRect* r) { if (query) query (); *r = rect; return 0; }
	int canResize () const { return resizable ? 0 : 1; }
	void onSize (ViewRect* r) { ++allocations; rect = *r; if (echo) echo (); }
};
struct VST3X11PluginUI : sigc::trackable {
	VST3X11PluginUI* _vst3 = this;
	Gtk::Widget outer, _gui_widget;
	IPlugView plug;
	bool _bridge_geometry = true, _resize_in_progress = false, _view_realized = true;
	int _req_width = 0, _req_height = 0;
	VST3X11PluginUI () { _gui_widget.parent = &outer; outer.size = {383,250}; }
	IPlugView* view () { return &plug; }
	Gtk::Widget* get_window () { return &outer; }
	Gtk::Widget* get_toplevel () { return &outer; }
	void view_size_allocate (Gtk::Allocation&);
	void resize_callback (int, int);
	void incoming () {
		plug.query = [this] {
			resize_callback (505, 303);
			resize_callback (540, 324);
			plug.rect = {0,0,540,324};
		};
		view_size_allocate (_gui_widget.size);
		plug.query = {};
	}
};
#include "methods.inc"

static void drain ()
{
	auto loop = Glib::MainContext::get_default ();
	int n = 0;
	while (loop->iteration (false)) { assert (++n < 10); }
}
int main ()
{
	VST3X11PluginUI ui;
	ui.incoming ();
	assert (!ui.outer.gtk_calls && !ui.plug.allocations);
	drain ();
	assert (ui.outer.gtk_calls == 1 && ui.outer.size.w == 540 && ui.outer.size.h == 358);
	ui._gui_widget.size = {540,324};
	ui.view_size_allocate (ui._gui_widget.size);
	assert (ui.plug.allocations == 0);

	// External GTK allocation, then a different requested size inside onSize.
	ui.plug.echo = [&] { ui.resize_callback (600, 360); };
	ui._gui_widget.size = {383,216};
	ui.view_size_allocate (ui._gui_widget.size);
	drain ();
	assert (ui.plug.allocations == 1 && ui.outer.gtk_calls == 1 && !ui.outer.gdk_calls);

	VST3X11PluginUI native;
	native._bridge_geometry = false;
	native.incoming ();
	drain ();
	assert (native.plug.allocations == 1 && !native.outer.gtk_calls && !native.outer.gdk_calls);
	native.resize_callback (540,324);
	assert (native.outer.gdk_calls == 1 && native.outer.size.h == 358);
	native.plug.resizable = false;
	native.resize_callback (450,260);
	assert (native._req_width == 450 && native._req_height == 260 && native._gui_widget.queue == 1);

	VST3X11PluginUI hidden;
	hidden.incoming ();
	hidden._gui_widget.mapped = false;
	{ VST3X11PluginUI closed; closed.incoming (); }
	drain ();
	assert (!hidden.outer.gtk_calls && !hidden.outer.gdk_calls);
}
