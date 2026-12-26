/*
 * Copyright (C) 2005-2006 Nick Mainsbridge <mainsbridge@gmail.com>
 * Copyright (C) 2005-2006 Sampo Savolainen <v2@iki.fi>
 * Copyright (C) 2005-2006 Taybin Rutkin <taybin@taybin.com>
 * Copyright (C) 2005-2007 Doug McLain <doug@nostar.net>
 * Copyright (C) 2005-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2005 Karsten Wiese <fzuuzf@googlemail.com>
 * Copyright (C) 2006-2015 David Robillard <d@drobilla.net>
 * Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2013-2014 John Emmas <john@creativepost.co.uk>
 * Copyright (C) 2014-2019 Robin Gareus <robin@gareus.org>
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

#include <cstdlib>
#include <cmath>
#include <cassert>

#include <algorithm>
#include <string>
#include <vector>

#include <sigc++/bind.h>
#include <ytkmm/checkbutton.h>

#include "pbd/error.h"
#include "pbd/stl_delete.h"
#include "pbd/memento_command.h"

#include "gtkmm2ext/colors.h"
#include "gtkmm2ext/gtk_ui.h"
#include "gtkmm2ext/utils.h"

#include "widgets/ardour_button.h"
#include "widgets/tooltips.h"

#include "ardour/event_type_map.h"
#include "ardour/mute_control.h"
#include "ardour/pannable.h"
#include "ardour/panner.h"
#include "ardour/panner_shell.h"

#include "audio_time_axis.h"
#include "dub_cues.h"
#include "dub_canvas.h"
#include "dub_canvas_playlist.h"
#include "editor_automation_line.h"
#include "enums.h"
#include "gui_thread.h"
#include "automation_time_axis.h"
#include "keyboard.h"
#include "playlist_selector.h"
#include "public_editor.h"
#include "audio_region_view.h"
#include "audio_streamview.h"
#include "ui_config.h"

#include "pbd/i18n.h"

using namespace std;
using namespace ARDOUR;
using namespace ArdourWidgets;
using namespace PBD;
using namespace Gtk;
using namespace Editing;

namespace Dubbing {

/* A display-only child axis. It deliberately has no stripable, controllable,
 * playlist or stream, so hiding it cannot deselect or edit the audio track.
 * The ordinary axis layout handles scrolling, resizing and track reordering.
 */
class CueLane final : public TimeAxisView
{
public:
	CueLane (AudioTimeAxisView& track, ArdourCanvas::Canvas& canvas)
		: SessionHandlePtr (track.session ())
		, TimeAxisView (track.session (), track.editor (), &track, canvas)
		, _id ("dub-lane-" + track.state_id ())
	{
		controls_base_unselected_name = "AutomationTrackControlsBase";
		controls_base_selected_name = "AutomationTrackControlsBaseSelected";
		controls_ebox.set_name (controls_base_unselected_name);
		time_axis_frame.set_name (controls_base_unselected_name);
		name_label.set_text (_("Реплики"));
		name_label.set_name ("TrackParameterName");
		name_label.set_alignment (Gtk::ALIGN_START, Gtk::ALIGN_CENTER);
		ArdourWidgets::set_tooltip (name_label, _("Реплики и время на шкале сессии"));
		name_label.set_width_chars (7);
		name_label.set_size_request (-1, -1);

		_takes.set_label (_("Дубли"));
		_takes.set_can_focus (false);
		ArdourWidgets::set_tooltip (_takes, _("Число регионов текущего плейлиста, пересекающих реплику. "
		                                      "Учитываются все слои, заглушённые регионы и отдельные фрагменты после разреза. "
		                                      "Точка означает наличие записи. Это не отметка утверждения."));
		bool enabled = false;
		_takes.set_active (get_gui_property ("show-takes", enabled) && enabled);
		_takes.signal_toggled ().connect ([this] {
			set_gui_property ("show-takes", _takes.get_active ());
			TakesChanged ();
		});
		controls_table.attach (_takes, 5, 6, 0, 1, Gtk::FILL, Gtk::SHRINK);
		_takes.show ();

		uint32_t h;
		set_height (get_gui_property ("height", h) ? h : preset_height (HeightNormal));
	}

	~CueLane () override { CatchDeletion (this); }
	std::string state_id () const override { return _id; }
	std::shared_ptr<Stripable> stripable () const override { return nullptr; }
	Gdk::Color color () const override { return parent->color (); }
	bool selectable () const override { return false; }
	bool can_edit_name () const override { return false; }
	bool marked_for_display () const override { return _enabled; }
	bool set_marked_for_display (bool enabled) override
	{
		if (_enabled == enabled) {
			return false;
		}
		_enabled = enabled;
		_editor.queue_redisplay_track_views ();
		return true;
	}

	void set_height (uint32_t h, TrackHeightMode mode = OnlySelf, bool from_idle = false) override
	{
		TimeAxisView::set_height (h, mode, from_idle);
		HeightChanged ();
	}

	bool show_takes () const { return _enabled && _takes.get_active (); }

	sigc::signal<void> HeightChanged;
	sigc::signal<void> TakesChanged;

private:
	const std::string _id;
	Gtk::CheckButton _takes;
	bool _enabled = false;
};

} // namespace Dubbing

AudioTimeAxisView::AudioTimeAxisView (PublicEditor& ed, Session* sess, ArdourCanvas::Canvas& canvas)
	: SessionHandlePtr (sess)
	, RouteTimeAxisView(ed, sess, canvas)
{
	UIConfiguration::instance().ParameterChanged.connect (sigc::mem_fun (*this, &AudioTimeAxisView::parameter_changed));
}

void
AudioTimeAxisView::set_route (std::shared_ptr<Route> rt)
{
	_route = rt;

	/* RouteTimeAxisView::set_route() sets up some things in the View,
	   so it must be created before RouteTimeAxis::set_route() is
	   called.
	*/
	_view = new AudioStreamView (*this);

	RouteTimeAxisView::set_route (rt);

	_view->apply_color (Gtkmm2ext::gdk_color_to_rgba (color()), StreamView::RegionColor);

	// Make sure things are sane...
	assert(!is_track() || is_audio_track());

	if (is_audio_track()) {
		controls_ebox.set_name ("AudioTrackControlsBaseUnselected");
		time_axis_frame.set_name ("AudioTrackControlsBaseUnselected");
	} else { // bus
		controls_ebox.set_name ("AudioBusControlsBaseUnselected");
		time_axis_frame.set_name ("AudioBusControlsBaseUnselected");
	}

	/* if set_state above didn't create a gain automation child, we need to make one */
	if (automation_child (GainAutomation) == 0) {
		create_automation_child (GainAutomation, false);
	}

	if (automation_child (TrimAutomation) == 0) {
		create_automation_child (TrimAutomation, false);
	}

	/* if set_state above didn't create a mute automation child, we need to make one */
	if (automation_child (MuteAutomation) == 0) {
		create_automation_child (MuteAutomation, false);
	}

	if (_route->panner_shell()) {
		_route->panner_shell()->Changed.connect (*this, invalidator (*this),
		                                         std::bind (&AudioTimeAxisView::ensure_pan_views, this, false), gui_context());
	}

	/* map current state of the route */

	processors_changed (RouteProcessorChange ());
	reset_processor_automation_curves ();
	ensure_pan_views (false);
	update_control_names ();

	if (is_audio_track()) {

		/* ask for notifications of any new RegionViews */
		_view->RegionViewAdded.connect (sigc::mem_fun(*this, &AudioTimeAxisView::region_view_added));
		_view->ContentsHeightChanged.connect (sigc::mem_fun (*this, &AudioTimeAxisView::update_dub_canvas));
		_route->mute_control ()->Changed.connect (route_connections, invalidator (*this),
		                                         std::bind (&AudioTimeAxisView::update_dub_canvas, this), gui_context ());

		if (!_editor.have_idled()) {
			/* first idle will do what we need */
		} else {
			first_idle ();
		}

	} else {
		post_construct ();
	}
}

AudioTimeAxisView::~AudioTimeAxisView ()
{
	_dub_takes.reset ();
	_dub_canvas.reset ();
	delete _view;
	_view = nullptr;
}

void
AudioTimeAxisView::set_dub_cues (const std::vector<Dubbing::Cue>& cues, const std::vector<size_t>& indices, int64_t offset_ms, bool lane)
{
	if (!_session || !_route || !is_audio_track ()) {
		return;
	}

	if (lane && !indices.empty () && !_dub_lane) {
		_dub_lane = std::make_shared<Dubbing::CueLane> (*this, parent_canvas);
		_dub_lane->HeightChanged.connect (sigc::mem_fun (*this, &AudioTimeAxisView::update_dub_canvas));
		_dub_lane->TakesChanged.connect (sigc::mem_fun (*this, &AudioTimeAxisView::update_dub_takes));
		/* Keep the cue lane immediately below the audio, above automation. */
		children.insert (children.begin (), _dub_lane);
	}
	if (_dub_lane) {
		_dub_lane->set_marked_for_display (lane && !indices.empty ());
	}
	if (indices.empty ()) {
		_dub_takes.reset ();
		_dub_canvas.reset ();
		return;
	}
	ArdourCanvas::Container* group = lane ? _dub_lane->canvas_display () : canvas_display ();
	if (!_dub_canvas || _dub_canvas->parent () != group) {
		_dub_canvas.reset (new Dubbing::CueCanvas (group, lane));
	}
	_dub_canvas->set_cues (cues, indices, offset_ms, _session->sample_rate ());
	update_dub_canvas ();
	update_dub_takes ();
}

void
AudioTimeAxisView::update_dub_takes ()
{
	if (!_session || !_route || !_dub_canvas || !_dub_lane || !_dub_lane->show_takes ()) {
		if (_dub_takes && _dub_canvas) {
			_dub_canvas->set_takes (Dubbing::TakeIndex ());
		}
		_dub_takes.reset ();
		return;
	}
	if (_dub_takes) {
		_dub_takes->queue ();
	} else if (auto tr = track ()) {
		_dub_takes = std::make_unique<Dubbing::TakeWatch> (tr, gui_context (), [this] (const Dubbing::TakeIndex& index) {
			_dub_canvas->set_takes (index);
		});
	}
}

void
AudioTimeAxisView::set_active_dub_cue (size_t index)
{
	if (_dub_canvas) {
		_dub_canvas->set_active (index);
	}
}

void
AudioTimeAxisView::update_dub_canvas ()
{
	if (!_dub_canvas || !_route) {
		return;
	}
	UIConfiguration& ui = UIConfiguration::instance ();
	const bool lane = _dub_lane && _dub_lane->marked_for_display ();
	const double h = lane ? _dub_lane->current_height () : current_height () - ceil (ui.get_vertical_region_gap () * ui.get_ui_scale ());
	_dub_canvas->set_view (_editor.get_current_zoom (), h, selected (), !_route->active () || _route->muted (), ui.get_ArdourSmallFont ());
}

void
AudioTimeAxisView::set_selected (bool yn)
{
	const bool changed = yn != selected ();
	RouteTimeAxisView::set_selected (yn);
	if (changed) {
		update_dub_canvas ();
	}
}

void
AudioTimeAxisView::set_samples_per_pixel (double spp)
{
	RouteTimeAxisView::set_samples_per_pixel (spp);
	update_dub_canvas ();
}

void
AudioTimeAxisView::first_idle ()
{
	_view->attach ();
	post_construct ();
}

AudioStreamView*
AudioTimeAxisView::audio_view()
{
	return dynamic_cast<AudioStreamView*>(_view);
}

void
AudioTimeAxisView::create_automation_child (const Evoral::Parameter& param, bool show)
{
	if (param.type() == NullAutomation) {
		return;
	}

	AutomationTracks::iterator existing = _automation_tracks.find (param);

	if (existing != _automation_tracks.end()) {

		/* automation track created because we had existing data for
		 * the processor, but visibility may need to be controlled
		 * since it will have been set visible by default.
		 */

		existing->second->set_marked_for_display (show);

		if (!no_redraw) {
			request_redraw ();
		}

		return;
	}

	if (param.type() == GainAutomation) {

		create_gain_automation_child (param, show);

	} else if (param.type() == TrimAutomation) {

		create_trim_automation_child (param, show);

	} else if (param.type() == PanWidthAutomation ||
	           param.type() == PanElevationAutomation ||
	           param.type() == PanAzimuthAutomation) {

		ensure_pan_views (show);

	} else if (param.type() == PluginAutomation) {

		/* handled elsewhere */

	} else if (param.type() == MuteAutomation) {

		create_mute_automation_child (param, show);


	} else {
		warning << "AudioTimeAxisView: unknown automation child " << EventTypeMap::instance().to_symbol(param) << endmsg;
	}
}

void
AudioTimeAxisView::show_all_automation (bool apply_to_selection)
{
	if (apply_to_selection) {
		_editor.get_selection().tracks.foreach_audio_time_axis (std::bind (&AudioTimeAxisView::show_all_automation, _1, false));
	} else {

		no_redraw = true;

		RouteTimeAxisView::show_all_automation ();

		no_redraw = false;
		request_redraw ();
	}
}

void
AudioTimeAxisView::show_existing_automation (bool apply_to_selection)
{
	if (apply_to_selection) {
		_editor.get_selection().tracks.foreach_audio_time_axis (std::bind (&AudioTimeAxisView::show_existing_automation, _1, false));
	} else {
		no_redraw = true;

		RouteTimeAxisView::show_existing_automation ();

		no_redraw = false;

		request_redraw ();
	}
}

void
AudioTimeAxisView::hide_all_automation (bool apply_to_selection)
{
	if (apply_to_selection) {
		_editor.get_selection().tracks.foreach_audio_time_axis (std::bind (&AudioTimeAxisView::hide_all_automation, _1, false));
	} else {
		no_redraw = true;

		RouteTimeAxisView::hide_all_automation();

		no_redraw = false;
		request_redraw ();
	}
}

void
AudioTimeAxisView::route_active_changed ()
{
	RouteTimeAxisView::route_active_changed();
	update_control_names ();
	update_dub_canvas ();

	if (!_route->active()) {
		controls_table.hide();
		inactive_table.show();
		RouteTimeAxisView::hide_all_automation();
	} else {
		inactive_table.hide();
		controls_table.show();
	}
}

void
AudioTimeAxisView::parameter_changed (string const & p)
{
	if (p == "vertical-region-gap") {
		_view->update_contents_height ();
	} else if (p == "font-scale" || p == "ui-font-family") {
		update_dub_canvas ();
	}
}


/**
 *    Set up the names of the controls so that they are coloured
 *    correctly depending on whether this route is inactive or
 *    selected.
 */

void
AudioTimeAxisView::update_control_names ()
{
	if (is_audio_track()) {
		if (_route->active()) {
			controls_base_selected_name = "AudioTrackControlsBaseSelected";
			controls_base_unselected_name = "AudioTrackControlsBaseUnselected";
		} else {
			controls_base_selected_name = "AudioTrackControlsBaseInactiveSelected";
			controls_base_unselected_name = "AudioTrackControlsBaseInactiveUnselected";
		}
	} else {
		if (_route->active()) {
			controls_base_selected_name = "BusControlsBaseSelected";
			controls_base_unselected_name = "BusControlsBaseUnselected";
		} else {
			controls_base_selected_name = "BusControlsBaseInactiveSelected";
			controls_base_unselected_name = "BusControlsBaseInactiveUnselected";
		}
	}

	if (selected()) {
		controls_ebox.set_name (controls_base_selected_name);
		time_axis_frame.set_name (controls_base_selected_name);
	} else {
		controls_ebox.set_name (controls_base_unselected_name);
		time_axis_frame.set_name (controls_base_unselected_name);
	}
}

void
AudioTimeAxisView::build_automation_action_menu (bool for_selection)
{
	RouteTimeAxisView::build_automation_action_menu (for_selection);
}
