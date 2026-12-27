// SPDX-License-Identifier: GPL-3.0-or-later
// Included in Surface. Use the same Session, playlist, undo cursor and owner
// thread as audio. Time values on this boundary are quarter-note ticks.
// Isolated live sessions only. Delivery feeds preallocated SPSC rings.
// FFT, LV2 inline pixels and JSON are handled exclusively by the owner.
Delivery::RTABufferListPtr buffers;
static constexpr unsigned window = 2048;
std::unique_ptr<DSP::FFTSpectrum> analyzer;
std::shared_ptr<Plugin> sampler;
mutable std::array<int, 32> spectrum {};
#include "rta.inc.h"

// Re-resolve the inline display after insert replacement and history edits.
// A removed plugin must not be kept alive as the source of the pad meters.
bool refresh_instruments () {
	sampler.reset ();
	bool midi = false;
	for (auto const& track : *tracks) {
		if (!std::dynamic_pointer_cast<MidiTrack> (track)) continue;
		midi = true;
		auto p = std::dynamic_pointer_cast<PluginInsert> (track->the_instrument ());
		if (p && p->plugin () && p->plugin ()->unique_id () == "urn:dawlab:octet" &&
		    p->plugin ()->has_inline_display ()) sampler = p->plugin ();
	}
	return midi;
}

void start_analysis () {
	if (!refresh_instruments () || !session.master_out ()) return;
	auto d = session.master_out ()->main_outs ();
	unsigned count = std::min (2u, d->input_streams ().n_audio ());
	if (!count || d->analysis_active ()) return;
	analyzer.reset (new DSP::FFTSpectrum (window, session.sample_rate ()));
	buffers.reset (new Delivery::RTABufferList);
	while (count--) buffers->push_back (std::make_shared<Delivery::RTARingBuffer> (session.sample_rate ()));
	d->set_analysis_buffers (buffers);
	d->set_analysis_active (true);
}

Json analysis () const {
	if (!live) return nullptr;
	std::array<float, window> chunk;
	std::array<int, 32> levels {};
	bool fresh = false;
	auto legacy=[&] (float* data) {
		analyzer->set_data_hann (data, window);
		analyzer->execute ();
		fresh = true;
		for (unsigned bin = 1; bin < window/2; ++bin) {
			auto hz = analyzer->freq_at_bin (bin);
			int band = std::clamp (int (3.2 * std::log2 (hz / 20.)), 0, 31);
			float db = analyzer->power_at_bin (bin);
			if (std::isfinite (db)) levels[band] = std::max (levels[band], std::clamp (int (db + 72.f), 0, 72));
		}
	};
	if (!rta.empty ()) consume_rta (legacy);
	if (buffers && std::none_of (rta.begin (),rta.end (),[] (RtaTap const& tap){return tap.shared;})) {
		for (auto const& ring : *buffers) {
			auto n = ring->read_space ();
			if (n < window) continue;
			ring->increment_read_idx (n - window);
			ring->read (chunk.data (), window);
			legacy (chunk.data ());
		}
	}
	if (fresh) spectrum = levels;
	// Exact 8-bar inline display from Octet, encoded by column height.
	Json pads = Json::array ();
	if (sampler) {
		auto surf = sampler->render_inline_display (96, 32);
		if (surf && surf->width == 96 && surf->height == 32 && surf->stride >= 384) {
			for (int pad = 0; pad < 8; ++pad) {
				int height = 0;
				for (int y = 0; y < 32; ++y) {
					uint32_t pixel;
					memcpy (&pixel, surf->data + y * surf->stride + (12 * pad + 5) * 4, 4);
					if (pixel == 0xff74ddaa) ++height;
				}
				pads.push_back (height);
			}
		}
	}
	auto const pos = session.transport_sample ();
	auto const bbt = Temporal::TempoMap::use ()->bbt_at (Temporal::timepos_t (pos));
	Timecode::Time tc;
	session.timecode_time (pos, tc);
    Json channels=Json::object ();
    Json maxima=Json::object ();
    Json monitors=Json::object ();
    Json indicators=Json::object (), activity=Json::object ();
    auto peaks=strip_peaks (channels,maxima,monitors,indicators,activity);
    Json moving=Json::object ();
    for (auto const& track : *tracks) {
        auto g = track->gain_control ();
        if (g && g->automation_state () != Off) moving[track->id ().to_s ()]=g->get_value ();
    }
    Json linked=Json::object ();
    if (audition && audition_key.value ("op","")=="console.vca_gain") {
        auto routes=session.get_routes ();
        for (auto const& r : *routes) if (r->gain_control () && r->gain_control ()->slaved ())
            linked[r->id ().to_s ()]=r->gain_control ()->get_value ();
        for (auto const& v : session.vca_manager ().vcas ()) if (v->slaved ())
            linked[vca_id (v)]=v->gain_control ()->get_value ();
    } else if (audition && !gesture_gains.empty ()) {
        auto routes=session.get_routes ();
        for (auto const& r : *routes) {
            if (r->route_group () && r->gain_control () && r->route_group ()->is_active () && r->route_group ()->is_gain ())
                linked[r->id ().to_s ()]=r->gain_control ()->get_value ();
        }
    }
	return {{"bpm", Temporal::TempoMap::use ()->tempo_at (Temporal::timepos_t (pos)).quarter_notes_per_minute ()},
	        {"bbt", {bbt.bars, bbt.beats, bbt.ticks}}, {"tc", {tc.hours, tc.minutes, tc.seconds, tc.frames}},
	        {"fader_pass",fader_progress ()},{"moving_faders",std::move (moving)},{"speed", session.actual_speed ()}, {"output_latency", session.worst_output_latency ()},
	        {"record_lead",capture ? record_lead : 0},
	        {"count_in_remaining",capture && counting ? session.remaining_latency_preroll () : 0},
	        {"pass",capture && loop_capture ? laps->load (std::memory_order_relaxed) + 1 : 0},
	        {"loop_play",session.get_play_loop ()}, {"range_play",session.get_play_range ()},
	        {"auto_return",session.config.get_auto_return ()}, {"click",Config->get_clicking ()},
	        {"monitoring",std::move (monitors)}, {"linked",std::move (linked)}, {"peaks", std::move (peaks)}, {"maxima",std::move (maxima)}, {"channels",std::move (channels)},
            {"indicators",std::move (indicators)}, {"midi_activity",std::move (activity)},
	        {"clock", Config->get_send_midi_clock ()}, {"row", requested_scene}, {"spectrum", spectrum}, {"pads", pads}};
}

using Note = Evoral::Note<Temporal::Beats>;
using NotePtr = std::shared_ptr<Note>;

template<class Fn>
void midi_regions (Fn fn) const {
	for (auto const& route : *tracks) {
		auto track = std::dynamic_pointer_cast<MidiTrack> (route);
		if (!track || !track->playlist ()) continue;
		auto list = track->playlist ()->region_list ();
		for (auto const& region : *list) {
			auto clip = std::dynamic_pointer_cast<MidiRegion> (region);
			if (clip) fn (track, clip);
		}
	}
}

static std::string midi_style (Evoral::ControlList::InterpolationStyle style) {
    return style==AutomationList::Discrete ? "discrete" : style==AutomationList::Linear ? "linear" : "";
}

Json music () const {
	using namespace Temporal;
	auto map = TempoMap::use ();
	auto const& meter = map->meter_at (timepos_t (0));
	auto const& tempo = map->tempo_at (timepos_t (0));
	Json tempos = Json::array ();
	for (auto const& tp : map->tempos ()) {
		tempos.push_back ({{"tick", tp.beats ().to_ticks ()}, {"bpm", tp.quarter_notes_per_minute ()},
		                   {"frame", tp.time ().samples ()}, {"ramp", tp.actually_ramped ()}});
	}
	Json clips = Json::array (), buses = Json::array (), scenes = Json::array ();
	std::set<int> slots;
	size_t total = 0;
	midi_regions ([&] (auto track, auto clip) {
		auto model = clip->model ();
		if (!model) return;
		auto lock = model->read_lock ();
		auto const offset = clip->start ().beats ().to_ticks ();
		auto const length = clip->length ().beats ().to_ticks ();
		Json notes = Json::array ();
		require (clips.size () < 4096, "music_limit");
		for (auto const& n : model->notes ()) {
			auto tick = n->time ().to_ticks () - offset;
			if (tick < 0 || tick >= length) continue;
			require (++total < 50000, "music_limit");
			notes.push_back ({tick, n->note (), n->length ().to_ticks (), n->velocity (), n->channel (), n->off_velocity ()});
		}
		std::sort (notes.begin (), notes.end ());
		// Musical positions need not be uniformly spaced on the timeline.
		// Include exact sample positions across tempo changes and ramps.
		Json positions = Json::array ();
		if (map->n_tempos ()>1) {
			auto absolute=clip->position ().beats ().to_ticks ();
			for (auto const& n:notes) {
				auto from=absolute+n[0].get<int64_t> ();
				auto until=std::min (absolute+length,from+n[2].get<int64_t> ());
				positions.push_back ({timepos_t::from_ticks (from).samples (),timepos_t::from_ticks (until).samples ()});
			}
		}
		Json cc = Json::array (), expression = Json::array (), programs = Json::array (), interpolation = Json::array ();
		for (auto const& item : model->controls ()) {
			auto type = item.first.type ();
			if (!item.second->list () || !midi_lane_type (type)) continue;
			bool first=true;
			for (auto const& point : item.second->list ()->events ()) {
				auto tick = point->when.beats ().to_ticks () - offset;
				if (tick < 0 || tick >= length) continue;
				require (++total < 50000, "music_limit");
				if (first) {
					first=false;
					auto kind=type==MidiCCAutomation ? "cc" : type==MidiPitchBenderAutomation ? "pitch"
					        : type==MidiNotePressureAutomation ? "poly" : "pressure";
					int number=type==MidiCCAutomation || type==MidiNotePressureAutomation ? int (item.first.id ()) : -1;
					auto style=midi_style (clip->midi_source ()->interpolation_of (item.first));
					if (!style.empty ()) interpolation.push_back ({kind,number,item.first.channel (),style});
				}
				if (type == MidiCCAutomation) {
					cc.push_back ({tick, item.first.id (), int (point->value), item.first.channel ()});
				} else {
					auto kind = type == MidiPitchBenderAutomation ? "pitch" : type == MidiNotePressureAutomation ? "poly" : "pressure";
					int key = type == MidiNotePressureAutomation ? int (item.first.id ()) : -1;
					expression.push_back ({tick, kind, int (point->value), item.first.channel (), key});
				}
			}
		}
		for (auto const& patch : model->patch_changes ()) {
			auto tick = patch->time ().to_ticks () - offset;
			if (tick < 0 || tick >= length) continue;
			require (++total < 50000, "music_limit");
			programs.push_back ({tick, patch->bank_msb (), patch->bank_lsb (), patch->program (), patch->channel ()});
		}
		std::sort (cc.begin (), cc.end ());
		std::sort (expression.begin (), expression.end ());
		std::sort (programs.begin (), programs.end ());
		Json pins = Json::array ();
		auto inst = std::dynamic_pointer_cast<PluginInsert> (track->the_instrument ());
		if (inst) {
			auto mapping = inst->output_map ();
			for (uint32_t pin = 0; pin < inst->output_streams ().n_audio (); ++pin) {
				bool valid;
				auto output = mapping.get (DataType::AUDIO, pin, &valid);
				pins.push_back (valid ? int (output) : -1);
			}
		}
		clips.push_back ({{"id", clip->id ().to_s ()}, {"track", track->id ().to_s ()},
		                  {"name", track->name ()}, {"region_name",clip->name ()}, {"note_mode",note_mode_name (track->note_mode ())},
                          {"muted",clip->muted ()},{"opaque",clip->opaque ()},{"position_locked",clip->position_locked ()},
                          {"layer",clip->layer ()},{"octet", bool (inst && inst->plugin () && inst->plugin ()->unique_id () == "urn:dawlab:octet")}, {"source", clip->midi_source ()->id ().to_s ()},
		                  {"frame", clip->position_sample ()}, {"end_frame", clip->position_sample () + clip->length_samples ()},
		                  {"start", clip->position ().beats ().to_ticks ()}, {"offset", offset},
		                  {"length", length}, {"notes", notes}, {"note_frames", positions}, {"cc", cc}, {"expression", std::move (expression)},
		                  {"interpolation", std::move (interpolation)}, {"programs", std::move (programs)}, {"pins", pins}, {"locked", clip->locked () || !clip->midi_source ()->writable ()},
		                  {"outputs", track->output ()->n_ports ().n_audio ()}});
	});
	for (auto const& track : *tracks) {
		auto box = track->triggerbox ();
		if (!box) continue;
		for (unsigned i = 0; i < 128; ++i) {
			auto t = box->trigger (i);
			if (!t) break;
			if (t->the_region ()) slots.insert (i);
		}
	}
	for (int i : slots) scenes.push_back (i);
	auto routes = session.get_routes ();
	for (auto const& r : *routes) {
		if (std::dynamic_pointer_cast<Track> (r) || r == session.master_out () || r == session.monitor_out ()) continue;
		auto gain = r->gain_control ();
		if (!gain) continue;
		buses.push_back ({{"id", r->id ().to_s ()}, {"name", r->name ()}, {"gain", gain->get_value ()},
		                  {"writable", manual_gain (gain)}});
	}
	std::sort (clips.begin (), clips.end (), [] (auto const& a, auto const& b) {
		return a["start"] == b["start"] ? a["id"] < b["id"] : a["start"] < b["start"];
	});
	std::sort (buses.begin (), buses.end (), [] (auto const& a, auto const& b) {return a["id"] < b["id"];});
	auto mode=session.config.get_record_mode ();
	return {{"properties",properties ()},{"punch_in",session.config.get_punch_in ()}, {"punch_out",session.config.get_punch_out ()},
	        {"auto_input",session.config.get_auto_input ()}, {"session_monitor",int (session.config.get_session_monitoring ())}, {"record_mode",mode==RecLayered ? "layered" : mode==RecSoundOnSound ? "sound_on_sound" : "replace"},
	        {"tuning", tuning_snapshot ()}, {"tunings", tuning_files ()},
	        {"soundfonts", soundfonts (file.path ().parent_path ())}, {"patterns", pattern_snapshot ()}, {"bpm", tempo.quarter_notes_per_minute ()}, {"tempos", tempos}, {"meter", {meter.divisions_per_bar (), meter.note_value ()}},
	        {"simple", map->n_tempos () == 1 && map->n_meters () == 1 && tempo.note_type () == 4},
	        {"output_db",session.master_volume () ? Json (accurate_coefficient_to_dB (session.master_volume ()->get_value ())) : Json (nullptr)},
            {"output_post",session.master_out () && session.master_out ()->volume_applies_to_output ()},
            {"windows_prefix",wine_prefix.empty () ? Json (nullptr) : Json (wine_prefix.string ())},
            {"windows_used",windows_used},
            {"room", room_snapshot ()}, {"console", console ()}, {"groups",route_links ()}, {"vcas",vca_rows ()}, {"mixes",mix_slots ()}, {"effects",effect_catalog ()}, {"markers", markers (false)}, {"ranges", markers (true)}, {"hidden_locations", markers (false,true)},
	        {"cycle", transport_marker (true)}, {"punch_range", transport_marker (false)},
            {"bounds_bbt",{location_bbt (session.current_start_sample ()),location_bbt (session.current_end_sample ())}},
            {"origin", session.current_start_sample ()}, {"fps", session.timecode_frames_per_second ()},
            {"drop", session.timecode_drop_frames ()}, {"tc_rate", session.sample_rate ()},
            {"offset", session.config.get_timecode_offset () * (session.config.get_timecode_offset_negative () ? 1 : -1)}, {"clips", clips}, {"buses", buses}, {"scenes", scenes}, {"ppqn", int (Temporal::Beats::PPQN)}};
}

int requested_scene = -1;
bool restore_arrangement = false;
void end_scene () {
	if (requested_scene >= 0) session.trigger_stop_all (true);
	if (restore_arrangement) session.config.set_triggerbox_overrides_disk_monitoring (false);
	restore_arrangement = false;
	requested_scene = -1;
}

Json scene (Json const& slot) {
	require (!armed () && slot.is_number_integer () && slot >= -1 && slot < 128);
	int i = slot.get<int> ();
	if (i < 0) end_scene ();
	else {
		bool found = false;
		for (auto const& track : *tracks) {
			auto box = track->triggerbox ();
			auto t = box ? box->trigger (i) : nullptr;
			if (t && t->the_region ()) found = true;
		}
		require (found, "empty_scene");
		if (!session.transport_rolling ()) {
			require (stopped () && session.transport_sample () < session.current_end_sample (), "cannot_play");
			attach_master ();
		}
		if (!session.config.get_triggerbox_overrides_disk_monitoring ()) {
			restore_arrangement = true;
			session.config.set_triggerbox_overrides_disk_monitoring (true);
		}
		requested_scene = i;
		session.trigger_cue_row (i);
		owner.await ([&] { return session.transport_rolling (); });
	}
	return snapshot ();
}

/*
 * Copyright (C) 2006-2015 David Robillard <d@drobilla.net>
 * Copyright (C) 2008-2012 Hans Baier <hansfbaier@googlemail.com>
 * Copyright (C) 2008-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2009-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2013-2014 John Emmas <john@creativepost.co.uk>
 * Copyright (C) 2013-2016 Tim Mayberry <mojofunk@gmail.com>
 * Copyright (C) 2013-2019 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2014-2017 Ben Loftis <ben@harrisonconsoles.com>
 * Copyright (C) 2015-2017 Nick Mainsbridge <mainsbridge@gmail.com>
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

// EDIT-01, ROLL-01/02. Adapted from Ardour MidiTimeAxisView::add_region, GPL-2.0-or-later:
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/midi_time_axis.cc#L1677-L1724
// Keep the whole-file region separate from its playlist copy. Snap is in the
// client; use absolute sample boundaries for non-constant tempo maps.
void make_midi_region (Json const& a, uint64_t& revision) {
    using namespace Temporal;
    require (!capture && stopped () && !armed () && requested_scene < 0, "stop_first");
    require (a.contains ("track") && a["track"].is_string () && a.contains ("start") && a["start"].is_number_unsigned ()
          && a.contains ("end") && a["end"].is_number_unsigned () && a["start"] < a["end"]
          && a["end"] <= session.current_end_sample ());
    std::shared_ptr<MidiTrack> track;
    for (auto const& r : *tracks) if (a["track"] == r->id ().to_s ()) track = std::dynamic_pointer_cast<MidiTrack> (r);
    auto pl = track ? track->playlist () : nullptr;
    require (pl && !pl->frozen () && !pl->shared (), "protected_track");
    timepos_t start (timepos_t (a["start"].get<samplepos_t> ()).beats ());
    timepos_t end (timepos_t (a["end"].get<samplepos_t> ()).beats ());
    require (end > start, "invalid_range");
    auto list = pl->region_list ();
    for (auto const& r : *list)
        require (end <= r->position () || start >= r->end_position (), "overlap");
    auto source = session.create_midi_source_by_stealing_name (track);
    require (source && source->writable (), "missing_source");
    // A region may be saved blank, or remain in the native source list
    // after undo. Keep its SMF across shutdown and independent validation.
    source->update_length (timepos_t (end.beats () - start.beats ()));
    source->set_allow_remove_if_empty (false);
    PBD::PropertyList whole;
    whole.add (ARDOUR::Properties::start, timecnt_t (BeatTime));
    whole.add (ARDOUR::Properties::length, start.distance (end));
    whole.add (ARDOUR::Properties::automatic, true);
    whole.add (ARDOUR::Properties::whole_file, true);
    whole.add (ARDOUR::Properties::name, fs::path (source->name ()).stem ().string ());
    whole.add (ARDOUR::Properties::opaque, session.config.get_draw_opaque_midi_regions ());
    auto parent = RegionFactory::create (source, whole);
    require (bool (parent), "missing_source");
    PBD::PropertyList props;
    props.add (ARDOUR::Properties::name, parent->name ());
    auto clip = std::dynamic_pointer_cast<MidiRegion> (RegionFactory::create (parent, props));
    require (clip && clip->model (), "missing_source");
    edit ({[this,pl,clip,start] (double add) {
        require (stopped () && !capture && !armed () && !pl->frozen () && !pl->shared (), "protected_track");
        if (add) pl->add_region (clip, start, 1., false);
        else pl->remove_region (clip);
        session.set_dirty ();
    },0,1},revision);
}

#include "session_options.inc.h"
#include "mpe.inc.h"
#include "note_batch.inc.h"
#include "patterns.inc.h"
#include "tuning.inc.h"
#include "section.inc.h"
#include "midi_note_mode.inc.h"
#include "midi_source_view.inc.h"
#include "midi_clips.inc.h"
#include "midi_expression.inc.h"

void music_edit (Json const& a, uint64_t& revision) {
	using namespace Temporal;
	require (a.is_object () && a.contains ("op") && a["op"].is_string ());
	auto num = [&] (char const* k, int lo, int hi) {
		require (a.contains (k) && a[k].is_number_integer () && a[k] >= lo && a[k] <= hi);
		return a[k].get<int> ();
	};
	if (a["op"].get<std::string> ().find ("location.") == 0) {
		location_edit (a, revision);
		return;
	}
	// TIME-04. Move the session range independently of the playlists.
	if (a["op"]=="session.set_end" || a["op"]=="session.fit_end") {
		auto range=session.locations ()->session_range_location ();
		require (range && !range->locked (),"locked_range");
		samplepos_t end=0;
		if (a["op"]=="session.fit_end") {
			end=last_playlist_end ();
		} else {
			require (a.contains ("frame") && a["frame"].is_number_unsigned () &&
			         a["frame"].get<uint64_t> ()<=(1ULL<<48),"clip_frame");
			end=a["frame"].get<samplepos_t> ();
		}
		require (end>session.current_start_sample (),"invalid_session_end");
		const auto before=range->end ();
		if (end==before.samples ()) return;
		timepos_t target (end);
		if (before.time_domain ()==Temporal::BeatTime) {
			target=timepos_t (target.beats ());
			if (target.samples ()<end) target=timepos_t (target.beats ()+Temporal::Beats::ticks (1));
		}
		edit ({[this,before,target] (double forward) {
			require (stopped () && !armed () && !capture && requested_scene<0,"stop_first");
			auto range=session.locations ()->session_range_location ();
			require (range && !range->locked (),"locked_range");
			auto const next=forward?target:before;
			require (next.samples ()>session.current_start_sample (),"invalid_session_end");
			set_range_end (range,next);
			if (session.transport_sample ()>next.samples ()) {
				session.request_locate (next.samples (), false, MustStop);
				owner.await ([&] { return stopped () && session.transport_sample ()==next.samples (); });
			}
			session.set_dirty ();
		},0,1},revision);
		return;
	}
	if (a["op"].get<std::string> ().rfind ("session.",0)==0) return settings_edit (a,revision);
	if (a["op"] == "arrangement.edit") return arrangement_edit (a,revision);
	if (a["op"] == "music.pattern_store") return pattern_store (a, revision);
	if (a["op"] == "music.note_mode") return set_note_mode (a, revision);
	if (a["op"] == "music.tuning") return set_tuning (a, revision);
	if (a["op"] == "music.region") return make_midi_region (a, revision);
	if (a["op"]=="music.transfer" || a["op"]=="music.trim" || a["op"]=="music.crop" || a["op"]=="music.split" ||
	    a["op"]=="music.delete" || a["op"]=="music.flag" || a["op"]=="music.rename") {
		return midi_clip_edit (a,revision);
	}
	if (a["op"] == "transport.set_loop" || a["op"] == "transport.set_punch") return set_transport_range (a,revision);
	if (a["op"] == "transport.punch") {
		require (a.contains ("in_enabled") && a.contains ("out_enabled") &&
		         a["in_enabled"].is_boolean () && a["out_enabled"].is_boolean ());
		const int before = int (session.config.get_punch_in ()) + 2 * int (session.config.get_punch_out ());
		const int after = int (a["in_enabled"].get<bool> ()) + 2 * int (a["out_enabled"].get<bool> ());
		edit ({[this] (double v) {
			require (stopped () && !capture && !armed () && session.punch_is_possible (), "stop_first");
			require (!v || transport_location (false), "punch_required");
			session.config.set_punch_in (int (v) & 1);
			session.config.set_punch_out (int (v) & 2);
			session.set_dirty ();
		}, double (before), double (after)}, revision);
		return;
	}
	if (a["op"] == "transport.auto_return") {
		require (a.contains ("enabled") && a["enabled"].is_boolean ());
		edit ({[this] (double v) {
			session.config.set_auto_return (bool (v));
			session.set_dirty ();
		}, double (session.config.get_auto_return ()), double (a["enabled"].get<bool> ())}, revision);
		return;
	}
	// gtk2_ardour/ardour_ui_options.cc: toggle_session_monitoring_in/disk.
	// These are defaults. Preserve explicit monitoring on the tracks.
	if (a["op"]=="transport.monitor") {
		require (a.contains ("choice") && a["choice"].is_number_unsigned () && a["choice"]<=3,"invalid_monitor");
		edit ({[this] (double v) {
			require (!capture && !armed (),"record_armed");
			session.config.set_session_monitoring (MonitorChoice (int (v)));
			session.set_dirty ();
		}, double (session.config.get_session_monitoring ()),double (a["choice"].get<unsigned> ())},revision);
		return;
	}
	if (a["op"] == "transport.auto_input") {
		require (a.contains ("enabled") && a["enabled"].is_boolean ());
		edit ({[this] (double v) {
			require (!capture && !armed (),"record_armed");
			session.config.set_auto_input (bool (v));
			session.set_dirty ();
		}, double (session.config.get_auto_input ()), double (a["enabled"].get<bool> ())}, revision);
		return;
	}
	if (a["op"] == "transport.record_mode") {
		require (a.contains ("mode") && (a["mode"]=="layered" || a["mode"]=="sound_on_sound" || a["mode"]=="replace"),"unsupported_mode");
		auto const next=a["mode"]=="layered" ? RecLayered : a["mode"]=="replace" ? RecNonLayered : RecSoundOnSound;
		edit ({[this] (double v) {
			require (stopped () && !capture && !armed () && requested_scene<0,"stop_first");
			session.config.set_record_mode (static_cast<RecordMode> (int (v)));
			session.set_dirty ();
		}, double (session.config.get_record_mode ()), double (next)}, revision);
		return;
	}
	if (a["op"] == "music.clock") {
		require (a.contains ("enabled") && a["enabled"].is_boolean ());
		edit ({[] (double v) { Config->set_send_midi_clock (bool (v)); },
		       double (Config->get_send_midi_clock ()), double (a["enabled"].get<bool> ())}, revision);
		return;
	}
	if (a["op"] == "music.tempo" || a["op"] == "music.meter") {
		auto map = TempoMap::use ();
		auto const& t = map->tempo_at (timepos_t (0));
		auto const& m = map->meter_at (timepos_t (0));
		require (map->n_tempos () == 1 && map->n_meters () == 1 && t.note_type () == 4, "complex_map");
		bool tempo = a["op"] == "music.tempo";
		double from = tempo ? t.quarter_notes_per_minute () : m.divisions_per_bar ();
		double to = tempo ? num ("bpm", 30, 300) : num ("beats", 1, 16);
		int denom = m.note_value ();
		edit ({[this, tempo, denom] (double v) {
			auto next = TempoMap::write_copy ();
			if (tempo) next->set_tempo (Tempo (v, 4), timepos_t (0));
			else next->set_meter (Meter (int (v), denom), timepos_t (0));
			if (TempoMap::update (next)) throw std::runtime_error ("map update failed");
			session.set_dirty ();
		}, from, to}, revision);
		return;
	}
	if (a["op"] == "music.bus") {
		require (a.contains ("bus") && a["bus"].is_string () && a.contains ("gain") && a["gain"].is_number ());
		auto routes = session.get_routes ();
		for (auto const& r : *routes) {
			if (a["bus"] != r->id ().to_s ()) continue;
			require (!std::dynamic_pointer_cast<Track> (r) && r != session.master_out () && r != session.monitor_out ());
			channel_gain (r,a["gain"].get<double> (),revision);
			return;
		}
		throw Rejected {"unknown_bus"};
	}
	require (a.contains ("clip") && a["clip"].is_string ());
	std::shared_ptr<MidiRegion> clip;
	midi_regions ([&] (auto, auto c) { if (a["clip"] == c->id ().to_s ()) clip = c; });
	require (clip && !clip->locked () && clip->midi_source ()->writable () && clip->model (), "protected_clip");
	if (a["op"]=="music.sequence") return sequence (a, clip, revision);
	if (a["op"]=="music.notes" || a["op"]=="music.quantize" || a["op"]=="music.mpe" || a["op"]=="music.mpe_quantize")
		return note_batch (a,clip,revision);
	if (a["op"]=="music.interpolation")
		return edit_interpolation (clip,a,num ("channel",0,15),num ("number",-1,127),revision);
	auto m = clip->model ();
	auto offset = clip->start ().beats ().to_ticks ();
	auto length = clip->length ().beats ().to_ticks ();
	int tick = num ("tick", 0, 1000000000), channel = num ("channel", 0, 15);
	require (tick < length);
	auto start = Beats::ticks (offset + tick);
	if (a["op"] == "music.cc") {
		int controller = num ("controller", 0, 119), value = num ("value", -1, 127);
		// Native MIDI files consume these two controllers as a bank
		// selector. A standalone point would disappear on reopening.
		require (controller != 0 && controller != 32, "bank_requires_program");
		return edit_midi_point (clip, Evoral::Parameter (MidiCCAutomation, channel, controller), start, value, revision);
	}
	if (a["op"] == "music.expression") {
		require (a.contains ("kind") && (a["kind"] == "pitch" || a["kind"] == "pressure" || a["kind"] == "poly"), "invalid_expression");
		bool pitch = a["kind"] == "pitch", poly = a["kind"] == "poly";
		int key = poly ? num ("key", 0, 127) : num ("key", -1, -1);
		int value = num ("value", -1, pitch ? 16383 : 127);
		auto type = pitch ? MidiPitchBenderAutomation : poly ? MidiNotePressureAutomation : MidiChannelPressureAutomation;
		return edit_midi_point (clip, Evoral::Parameter (type, channel, poly ? key : 0), start, value, revision);
	}
	if (a["op"] == "music.program") {
		int bank = (num ("bank_msb", 0, 127) << 7) | num ("bank_lsb", 0, 127);
		return edit_midi_program (m, start, channel, bank, num ("program", -1, 127), revision);
	}
	auto cmd = std::shared_ptr<MidiModel::NoteDiffCommand> (m->new_note_diff_command ());
	int key = num ("key", 0, 127);
	bool adding = a["op"] == "music.add";
	bool removing = a["op"] == "music.remove";
	require (adding || removing || a["op"] == "music.change");
	{
		auto lock = m->read_lock ();
		NotePtr target;
		for (auto const& n : m->notes ()) {
			if (n->time () == start && n->note () == key && n->channel () == channel) {
				require (!target, "ambiguous_note");
				target = n;
			}
		}
		require (adding ? !target : bool (target), "note_conflict");
		if (removing) cmd->remove (target);
		else {
			int pos = adding ? tick : num ("to", 0, 1000000000);
			int pitch = adding ? key : num ("pitch", 0, 127);
			int vel = num ("velocity", 1, 127), duration = num ("length", 1, 1000000000);
			require (pos + duration <= length, "outside_clip");
			auto at = Beats::ticks (offset + pos), len = Beats::ticks (duration);
			for (auto const& n : m->notes ()) {
				if (n == target || n->note () != pitch || n->channel () != channel) continue;
				require (at + len <= n->time () || at >= n->time () + n->length (), "note_overlap");
			}
			if (adding) {
				auto n = std::make_shared<Note> (channel, at, len, pitch, vel);
				n->set_id (Evoral::next_event_id ());
				cmd->add (n);
			} else {
				using D = MidiModel::NoteDiffCommand;
				if (target->time () != at) cmd->change (target, D::StartTime, at);
				if (target->length () != len) cmd->change (target, D::Length, len);
				if (target->note () != pitch) cmd->change (target, D::NoteNumber, uint8_t (pitch));
				if (target->velocity () != vel) cmd->change (target, D::Velocity, uint8_t (vel));
			}
		}
	}
	edit ({[this, m, cmd] (double forward) {
		if (forward) m->apply_diff_command_only (cmd.get ());
		else { cmd->undo (); m->set_edited (true); }
		session.set_dirty ();
	}, 0, 1}, revision);
}
