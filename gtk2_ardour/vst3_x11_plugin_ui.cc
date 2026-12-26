/*
 * Copyright (C) 2020 Robin Gareus <robin@gareus.org>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */

#ifdef WAF_BUILD
#include "gtk2ardour-config.h"
#endif

#include <ytkmm/socket.h>

#include "pbd/unwind.h"

#include "ardour/plugin_insert.h"
#include "ardour/vst3_plugin.h"

#include "gtkmm2ext/gui_thread.h"

#include "vst3_x11_plugin_ui.h"

#ifdef __linux__
#include <dlfcn.h>
#include "ardour/vst3_module.h"
#include "lab_yabridge_geometry.h"
#include "lab_vst3_resize_target.h"
#endif

#include <ydk/gdkx.h> /* must come later than glibmm/object.h */

using namespace ARDOUR;
using namespace Steinberg;

#ifdef __linux__
namespace {
// The bridge can pump GUI work while getSize is waiting on Winelib.
// Only capture during the query, never on a host-initiated onSize echo.
struct SizeQuery {
	VST3X11PluginUI* owner;
	int width = 0;
	int height = 0;
};
thread_local SizeQuery* current_query = nullptr;
}
#endif

VST3X11PluginUI::VST3X11PluginUI (std::shared_ptr<PlugInsertBase> pib, std::shared_ptr<VST3Plugin> vst3)
	: VST3PluginUI (pib, vst3)
{
	pack_start (_gui_widget, true, true);

	_gui_widget.signal_realize().connect (mem_fun (*this, &VST3X11PluginUI::view_realized));
	_gui_widget.signal_size_request ().connect (mem_fun (*this, &VST3X11PluginUI::view_size_request));
	_gui_widget.signal_size_allocate ().connect (mem_fun (*this, &VST3X11PluginUI::view_size_allocate));
	_gui_widget.signal_scroll_event ().connect (sigc::mem_fun (*this, &VST3X11PluginUI::forward_scroll_event), false);

#if 0
	_gui_widget.add_events (Gdk::POINTER_MOTION_HINT_MASK | Gdk::SCROLL_MASK | Gdk::KEY_PRESS_MASK | Gdk::KEY_RELEASE_MASK | Gdk::BUTTON_PRESS_MASK|Gdk::BUTTON_RELEASE_MASK|Gdk::ENTER_NOTIFY_MASK|Gdk::LEAVE_NOTIFY_MASK|Gdk::SCROLL_MASK);
#endif

	_gui_widget.show ();
}

VST3X11PluginUI::~VST3X11PluginUI ()
{
#ifdef __linux__
	_bridge_geometry.reset ();
#endif
	assert (_view_realized);
	_vst3->close_view ();
}

void
VST3X11PluginUI::view_realized ()
{
	IPlugView* view = _vst3->view ();
	if (!view) {
		return;
	}
	Window window = _gui_widget.get_id ();
	if (kResultOk != view->attached (reinterpret_cast<void*> (window), Steinberg::kPlatformTypeX11EmbedWindowID)) {
		assert (0);
#ifdef __linux__
	} else {
		auto info = std::dynamic_pointer_cast<VST3PluginInfo> (_vst3->get_info ());
		if (info && info->m) {
			if (info->m->has_symbol ("yabridge_version")) {
				_bridge_geometry.reset (new DAWLab::YabridgeGeometry (_gui_widget, DAWLab::YabridgeGeometry::VST3Socket));
			} else {
				dlerror ();
			}
		}
#endif
	}
	_view_realized = true;
#if 0
	_gui_widget.set_sensitive (true);
	_gui_widget.set_can_focus (true);
	_gui_widget.grab_focus ();
#endif

	ViewRect rect;
	if (view->getSize (&rect) == kResultOk) {
		_req_width  = rect.right - rect.left;
		_req_height = rect.bottom - rect.top;
	}
	_gui_widget.queue_resize ();
}

void
VST3X11PluginUI::view_size_request (GtkRequisition* requisition)
{
	requisition->width  = _req_width;
	requisition->height = _req_height;
}

void
VST3X11PluginUI::view_size_allocate (Gtk::Allocation& allocation)
{
	IPlugView* view = _vst3->view ();
	if (!view || !_view_realized) {
		return;
	}
	PBD::Unwinder<bool> uw (_resize_in_progress, true);

	ViewRect rect;
	tresult result;
#ifdef __linux__
	if (_bridge_geometry && _gui_widget.get_mapped ()) {
		SizeQuery query {this};
		{
			PBD::Unwinder<SizeQuery*> capture (current_query, &query);
			result = view->getSize (&rect);
		}
		if (query.width > 0 && query.height > 0 &&
		    (query.width != allocation.get_width () || query.height != allocation.get_height ())) {
			// GTK is still allocating. Consume the last request once, after unwinding.
			// Never write the stale allocation back to the plug-in first.
			auto apply = [this, query] {
				if (_bridge_geometry && _gui_widget.get_mapped ()) {
					resize_callback (query.width, query.height);
				}
			};
#ifdef HAVE_SIGCPP2_12_1
			Glib::signal_idle ().connect_once (sigc::track_object (apply, *this));
#else
			Glib::signal_idle ().connect_once (sigc::track_obj (apply, *this));
#endif
			return;
		}
	} else
#endif
	{
		result = view->getSize (&rect);
	}
	if (result == kResultOk
	    && ! (rect.right - rect.left == allocation.get_width () && rect.bottom - rect.top ==  allocation.get_height ()))
	{
		rect.right = rect.left + allocation.get_width ();
		rect.bottom = rect.top + allocation.get_height ();
#if 0
		if (view->checkSizeConstraint (&rect) != kResultTrue) {
			view->getSize (&rect);
		}
		allocation.set_width (rect.right - rect.left);
		allocation.set_height (rect.bottom - rect.top);
#endif
		if (view->canResize() == kResultTrue) {
			view->onSize (&rect);
		}
	}
}

void
VST3X11PluginUI::resize_callback (int width, int height)
{
#ifdef __linux__
	if (_resize_in_progress && current_query && current_query->owner == this) {
		current_query->width = width;
		current_query->height = height;
		return;
	}
#endif
	IPlugView* view = _vst3->view ();
	if (!view || _resize_in_progress) {
		return;
	}
	if (view->canResize() == kResultTrue) {
#ifdef __linux__
		if (_bridge_geometry && _view_realized && _gui_widget.get_mapped ()) {
			Gtk::Widget* top = _gui_widget.get_toplevel ();
			if (top && top->get_mapped () && GTK_IS_WINDOW (top->gobj ())) {
				Gtk::Allocation const child = _gui_widget.get_allocation ();
				Gtk::Allocation const outer = top->get_allocation ();
				int w, h;
				if (!DAWLab::vst3_resize_target (width, child.get_width (), outer.get_width (), w) ||
				    !DAWLab::vst3_resize_target (height, child.get_height (), outer.get_height (), h)) {
					return;
				}
				// Let GTK track its own configure request. Never adjust the socket minimum
				// or call onSize here: allocation already handles host-initiated changes.
				PBD::Unwinder<bool> uw (_resize_in_progress, true);
				gtk_window_resize (GTK_WINDOW (top->gobj ()), w, h);
				return;
			}
		}
#endif
		gint xx, yy;
		if (gtk_widget_translate_coordinates (
		    GTK_WIDGET(_gui_widget.gobj()),
		    GTK_WIDGET(get_toplevel()->gobj()),
		    0, 0, &xx, &yy))
		{
			get_window()->resize (width + xx, height + yy);
		}
	} else {
		_req_width  = width;
		_req_height = height;
		_gui_widget.queue_resize ();
	}
}

bool
VST3X11PluginUI::on_window_show (const std::string& /*title*/)
{
	IPlugView* view = _vst3->view ();
	if (!view) {
		return false;
	}
	gtk_widget_realize (GTK_WIDGET(_gui_widget.gobj()));
	_gui_widget.show_all ();
	_gui_widget.queue_resize ();
	return true;
}

void
VST3X11PluginUI::on_window_hide ()
{
	_gui_widget.hide ();
}

void
VST3X11PluginUI::grab_focus ()
{
#if 1
	IPlugView* view = _vst3->view ();
	if (view) {
		view->onFocus (true);
	}
#endif
}
