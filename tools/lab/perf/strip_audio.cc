// SPDX-License-Identifier: GPL-3.0-or-later
// Private worker for strip_audio.py. Only opens its own synthetic sessions.
#include <algorithm>
#include <array>
#include <fstream>
#include <glibmm/miscutils.h>
#include <iostream>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#include "common.h"
#include "pbd/unwind.h"
#include "evoral/Curve.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/butler.h"
#include "ardour/delivery.h"
#include "ardour/export_channel_configuration.h"
#include "ardour/export_filename.h"
#include "ardour/export_format_specification.h"
#include "ardour/export_handler.h"
#include "ardour/export_status.h"
#include "ardour/export_timespan.h"
#include "ardour/gain_control.h"
#include "ardour/midi_state_tracker.h"
#include "ardour/pannable.h"
#include "ardour/panner.h"
#include "ardour/panner_shell.h"
#include "ardour/phase_control.h"
#include "ardour/playlist.h"
#include "ardour/process_thread.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/session_directory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"

using namespace ARDOUR;
using namespace Temporal;
using namespace std;

namespace {
const unsigned static_block = 1024;
const unsigned play_block = 4096;
const unsigned rate = 48000;
const unsigned frames = 16384;

void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

enum class Curve { Off, Native, Linear, Step, Spline, Point, Late, Empty };

struct Strip {
	string name;
	unsigned channels;
	unsigned outputs;
	string panner;
	double position;
	double width;
	double trim;
	double fader;
	int invert;
	bool muted = false;
	bool bypass = false;
	bool use_default = false;
	Curve gain_curve = Curve::Off;
	Curve trim_curve = Curve::Off;

	Curve position_curve = Curve::Off;
	Curve width_curve = Curve::Off;

	bool pan_play () const { return position_curve != Curve::Off || width_curve != Curve::Off; }
	bool automated () const { return gain_curve != Curve::Off || trim_curve != Curve::Off || pan_play (); }
	unsigned block_size () const { return automated () ? play_block : static_block; }
};

Strip pan_case (string name, string panner, Curve position, Curve width = Curve::Empty,
                Curve gain = Curve::Off, Curve trim = Curve::Off)
{
	// Saved manual values are deliberately different from both descriptor
	// defaults, even when only one automation list contains points.
	Strip strip {name, panner == "1in2out" ? 1u : 2u, 2, panner, .4375, -.625, .875, 1.125, -1};
	strip.position_curve = position;
	strip.width_curve = width;
	strip.gain_curve = gain;
	strip.trim_curve = trim;
	return strip;
}

const Strip strips[] = {
	{"mono", 1, 2, "1in2out", .3125, 0, 1.25, .625, 0},
	{"balance", 2, 2, "balance", .75, 0, .875, 1.125, 1},
	{"width", 2, 2, "2in2out", .4375, -.625, 1.125, .75, 0},
	{"muted", 2, 2, "balance", .75, 0, .875, 1.125, 1, true},
	{"decimal", 2, 2, "2in2out", .6031, .5937, .81723, 1.07321, -1},
	{"default", 2, 2, "balance", .5, 0, 1., 1., -1, false, false, true},
	{"bypass", 2, 2, "balance", .25, 0, 1.625, 1.25, -1, false, true},
	{"direct", 1, 1, "", 0, 0, .625, .4375, 0},
	{"gain-play", 2, 2, "balance", .375, 0, .875, 1., -1, false, false, false, Curve::Native},
	{"trim-play", 2, 2, "balance", .375, 0, .875, 1., -1, false, false, false, Curve::Off, Curve::Native},
	{"both-play", 2, 2, "2in2out", .4375, -.625, .875, 1., 1, false, false, false, Curve::Native, Curve::Native},
	{"gain-point", 1, 2, "1in2out", .3125, 0, 1.25, .625, 0, false, false, false, Curve::Point},
	{"trim-point", 1, 1, "", 0, 0, .625, .4375, -1, false, false, false, Curve::Off, Curve::Point},
	{"linear-play", 2, 2, "balance", .5, 0, .875, 1., -1, false, false, false, Curve::Linear, Curve::Linear},
	{"step-gain", 1, 1, "", 0, 0, 1., .875, -1, false, false, false, Curve::Step},
	{"step-trim", 2, 2, "balance", .5, 0, .875, 1., -1, false, false, false, Curve::Off, Curve::Step},
	{"gain-empty", 1, 1, "", 0, 0, 1., .625, -1, false, false, false, Curve::Empty},
	{"trim-empty", 1, 1, "", 0, 0, .4375, 1., -1, false, false, false, Curve::Off, Curve::Empty},
	{"late-play", 2, 2, "balance", .375, 0, .875, 1., -1, false, false, false, Curve::Late, Curve::Late},
	{"spline-play", 2, 2, "balance", .75, 0, .875, 1., -1, false, false, false, Curve::Spline, Curve::Spline},
	pan_case ("pan-mono", "1in2out", Curve::Linear),
	pan_case ("pan-balance", "balance", Curve::Step),
	pan_case ("pan-pair", "2in2out", Curve::Linear, Curve::Linear),
	pan_case ("pan-position", "2in2out", Curve::Linear),
	pan_case ("pan-width", "2in2out", Curve::Empty, Curve::Linear),
	pan_case ("pan-empty", "2in2out", Curve::Empty),
	pan_case ("pan-point", "2in2out", Curve::Point, Curve::Point),
	pan_case ("pan-late", "1in2out", Curve::Late),
	pan_case ("pan-levels", "2in2out", Curve::Linear, Curve::Step, Curve::Native, Curve::Native),
	pan_case ("pan-curved", "balance", Curve::Spline),
	pan_case ("pan-mono-empty", "1in2out", Curve::Empty),
	pan_case ("pan-balance-empty", "balance", Curve::Empty),
};

string uri (const Strip& strip)
{
	return "http://ardour.org/plugin/panner_" + strip.panner;
}

using Style = Evoral::ControlList::InterpolationStyle;

Style interpolation (Curve curve, bool trim)
{
	switch (curve) {
		case Curve::Step: return Style::Discrete;
		case Curve::Linear: return Style::Linear;
		case Curve::Spline: return Style::Curved;
		default: return trim ? Style::Logarithmic : Style::Exponential;
	}
}

void automate (shared_ptr<GainControl> control, Curve curve, bool trim)
{
	if (curve == Curve::Off) {
		return;
	}
	auto list = control->alist ();
	check (list && list->empty () && list->set_interpolation (interpolation (curve, trim)),
	       "Unsupported automation list");
	if (curve == Curve::Point) {
		list->fast_simple_add (timepos_t (5000), trim ? 1.125 : .375);
	} else if (curve == Curve::Late) {
		list->fast_simple_add (timepos_t::from_superclock (1749301), trim ? .36791 : 1.06473);
		list->fast_simple_add (timepos_t::from_superclock (66337717), trim ? 1.52389 : .25317);
	} else if (curve != Curve::Empty) {
		// Adjacent steps straddle the first process boundary. The last
		// segment ends inside a later block, exercising endpoint holding.
		struct Point { int at; double gain; double trim; };
		for (auto p : {Point {0, .3125, 1.25}, {503, 1.125, .9375}, {2497, .25, 1.375},
		               {4095, .125, 1.5}, {4096, 1.625, .25}, {6171, .5, 1.125},
		               {8192, .875, .75}, {12345, 1.25, .3125}, {15020, .375, 1.0625}}) {
			list->fast_simple_add (timepos_t (p.at), trim ? p.trim : p.gain);
		}
	}
	control->set_automation_state (Play);
}

Style pan_style (Curve curve)
{
	switch (curve) {
		case Curve::Step: return Style::Discrete;
		case Curve::Spline: return Style::Curved;
		default: return Style::Linear;
	}
}

void pan_points (shared_ptr<AutomationControl> control, Curve curve, bool width)
{
	auto list = control->alist ();
	check (list && list->empty () && list->set_interpolation (pan_style (curve)), "Invalid pan list");
	if (curve == Curve::Point) {
		list->fast_simple_add (timepos_t (5000), width ? -.375 : .625);
	} else if (curve == Curve::Late) {
		list->fast_simple_add (timepos_t::from_superclock (1749301), .23719);
		list->fast_simple_add (timepos_t::from_superclock (66337717), .93751);
	} else if (curve != Curve::Empty) {
		struct Point { int at; double position; double width; };
		for (auto p : {Point {0, .3125, .375}, {503, .8125, -.75}, {2497, .15625, .8125},
		               {4095, .8125, -1.}, {4096, .1875, 1.}, {6171, .9375, -.9375},
		               {8192, .03125, .5}, {12345, .6875, .75}, {15020, .4375, -.625}}) {
			list->fast_simple_add (timepos_t (p.at), width ? p.width : p.position);
		}
	}
}

void create (Session& s, const Strip& strip)
{
	s.config.set_default_time_domain (AudioTime);
	auto tracks = s.new_audio_track (strip.channels, strip.outputs, nullptr, 1, "Voice", PresentationInfo::max_order, Normal, false);
	check (tracks.size () == 1, "Cannot create audio track");
	auto& track = *tracks.front ();
	if (strip.outputs > 1) {
		auto shell = track.panner_shell ();
		if (!strip.use_default) {
			shell->select_panner_by_uri (uri (strip));
		}
		auto pan = track.panner ();
		check (pan && shell->current_panner_uri () == uri (strip), "Unexpected panner");
		if (strip.panner == "2in2out") {
			pan->set_width (strip.width);
		}
		pan->set_position (strip.position);
		shell->set_bypassed (strip.bypass);
	}
	track.trim_control ()->set_value (strip.trim, PBD::Controllable::NoGroup);
	track.gain_control ()->set_value (strip.fader, PBD::Controllable::NoGroup);
	if (strip.invert >= 0) {
		track.phase_control ()->set_phase_invert (strip.invert, true);
	}
	if (strip.muted) {
		track.mute_control ()->set_value (1., PBD::Controllable::NoGroup);
	}

	SourceList sources;
	for (unsigned c = 0; c < strip.channels; ++c) {
		auto path = s.session_directory ().sound_path () + "/probe" + to_string (c) + ".wav";
		auto source = SourceFactory::createWritable (DataType::AUDIO, s, path, rate);
		auto file = dynamic_pointer_cast<SndFileSource> (source);
		check (!!file, "Cannot create PCM file");
		vector<Sample> samples (frames);
		for (int i = 0; i < int (samples.size ()); ++i) {
			// Different signed sequences, exact binary fractions and unaligned spikes.
			samples[i] = c ? (i * 331 % 967 - 519) / 2048.f : (i * 239 % 991 - 428) / 2048.f;
			if ((i + 17 * c) % 257 == 0) {
				samples[i] = c ? .75f : -.8125f;
			}
		}
		check (file->write (samples.data (), samples.size ()) == samplecnt_t (samples.size ()), "Short write");
		file->flush ();
		file->mark_immutable ();
		sources.push_back (source);
	}
	PBD::PropertyList props;
	props.add (Properties::name, string ("Probe"));
	props.add (Properties::start, timepos_t (7));
	props.add (Properties::length, timecnt_t (16000));
	auto region = dynamic_pointer_cast<AudioRegion> (RegionFactory::create (sources, props));
	check (!!region, "Cannot create clip");
	region->set_fade_in_active (false);
	region->set_fade_out_active (false);
	track.playlist ()->add_region (region, timepos_t (strip.automated () ? 0 : 13));
	s.set_session_extents (timepos_t (0), timepos_t (frames));
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	// MuteControl queues changes for the audio thread. Wait for acknowledgment
	// before detaching Dummy, even on a machine slower than one audio cycle.
	auto deadline = g_get_monotonic_time () + 5000000;
	while (g_get_monotonic_time () < deadline) {
		{
			PBD::Mutex::Lock lock (s.engine ().process_lock ());
			if (track.muted () == strip.muted) {
				break;
			}
		}
		g_usleep (1000);
	}
	s.engine ().set_session (nullptr);
	s.butler ()->wait_until_finished ();
	check (track.muted () == strip.muted, "Mute did not settle");
	automate (track.gain_control (), strip.gain_curve, false);
	automate (track.trim_control (), strip.trim_curve, true);
	if (strip.pan_play ()) {
		auto pan = track.pannable ();
		pan_points (pan->pan_azimuth_control, strip.position_curve, false);
		pan_points (pan->pan_width_control, strip.width_curve, true);
		pan->set_automation_state (Play);
	}
	check (!s.save_state (""), "Cannot save session");
	cout << "TRACK " << track.id ().to_s () << endl;
}

struct Loan {
	ProcessThread* thread;
	explicit Loan (Session& s) : thread (s.engine ().main_thread ())
	{
		check (!ProcessThread::have_thread_buffers (), "Thread buffers already in use");
		thread->get_buffers ();
	}
	~Loan () { thread->drop_buffers (); }
};

struct Span {
	string stage;
	string basename;
	unsigned start;
	unsigned end;
};

// The nonzero starts must be genuine transport locates, not slices from a
// full pass. No two neighboring spans are contiguous in the probe.
const Span spans[] = {
	{"export", "ports", 0, frames},
	{"seek", "seek", 2817, 12547},
	{"edge", "edge", 4089, 8366},
	{"jump", "jump", 4096, 8192},
};

void check_list (shared_ptr<AutomationControl> control, Curve curve, Style mode)
{
	auto list = control->alist ();
	unsigned expected = 9;
	switch (curve) {
		case Curve::Empty: expected = 0; break;
		case Curve::Point: expected = 1; break;
		case Curve::Late: expected = 2; break;
		default: break;
	}
	check (control->automation_playback () && list && list->automation_state () == Play
	       && list->time_domain () == AudioTime && list->interpolation () == mode
	       && list->size () == expected, "Unexpected saved automation");
}

void check_control (shared_ptr<GainControl> control, Curve curve, double manual, bool trim)
{
	if (curve == Curve::Off) {
		// PBD::Controllable::set_state reads the XML text into a float.
		check (!control->automation_playback () && control->get_value () == float (manual), "Unexpected manual level");
		return;
	}
	check_list (control, curve, interpolation (curve, trim));
}

void check_pan (AudioTrack& track, const Strip& strip)
{
	auto p = track.pannable ();
	check (p->automation_state () == Play, "Pannable was not restored in Play");
	check_list (p->pan_azimuth_control, strip.position_curve, pan_style (strip.position_curve));
	check_list (p->pan_width_control, strip.width_curve, pan_style (strip.width_curve));
	for (auto c : {p->pan_elevation_control, p->pan_frontback_control, p->pan_lfe_control}) {
		check_list (c, Curve::Empty, Style::Linear);
	}
}

ofstream binary (const string& name)
{
	ofstream stream;
	stream.exceptions (ios::badbit | ios::failbit);
	stream.open (name + ".f32", ios::binary);
	return stream;
}

// The panner overwrites its scratch vectors with coefficients. For
// diagnostics, request the same vector again from each reopened Evoral list.
// The independent port exporter does not make these additional reads.
void trace_pan (ofstream& out, shared_ptr<AutomationControl> control, unsigned start, unsigned count)
{
	array<pan_t, play_block> samples;
	check (count <= samples.size () && control->list ()->curve ().rt_safe_get_vector (
	           timepos_t (start), timepos_t (start + count), samples.data (), count), "No pan vector");
	out.write (reinterpret_cast<const char*> (samples.data ()), count * sizeof (pan_t));
}

template <typename Process>
void play (Session& s, AudioTrack& track, const Strip& strip, Process process)
{
	// Amp::setup_gain_automation only enters Play when rolling or bouncing.
	// Mirror the private guard in Session::write_one_track on the detached
	// test session, under the process lock. Keep the actual Dummy cycle size.
	// The separate PortExportChannel run never uses this guard.
	PBD::Unwinder<bool> bounce (s._bounce_processing_active, true);
	auto capture = [&] (const Span& span, const string& name, unsigned block, bool padded, bool trace) {
		auto out = binary (name);
		ofstream gain, trim, position, width;
		if (trace && strip.pan_play ()) {
			position = binary (name + "-position");
			if (strip.panner == "2in2out") {
				width = binary (name + "-width");
			}
		}
		if (trace && strip.gain_curve != Curve::Off) {
			gain = binary (name + "-gain");
		}
		if (trace && strip.trim_curve != Curve::Off) {
			trim = binary (name + "-trim");
		}
		for (unsigned pos = span.start; pos < span.end; pos += block) {
			unsigned keep = min (block, span.end - pos);
			unsigned count = padded ? block : keep;
			process (pos, count, &out, keep);
			if (position.is_open ()) {
				trace_pan (position, track.pannable ()->pan_azimuth_control, pos, count);
			}
			if (width.is_open ()) {
				trace_pan (width, track.pannable ()->pan_width_control, pos, count);
			}
			if (gain.is_open ()) {
				gain.write (reinterpret_cast<const char*> (s.gain_automation_buffer ()), count * sizeof (gain_t));
			}
			if (trim.is_open ()) {
				trim.write (reinterpret_cast<const char*> (s.trim_automation_buffer ()), count * sizeof (gain_t));
			}
		}
		out.close ();
		for (auto f : {&gain, &trim, &position, &width}) {
			if (f->is_open ()) {
				f->close ();
			}
		}
	};
	for (auto const& span : spans) {
		cout << "RANGE " << span.start << ' ' << span.end << endl;
		capture (span, span.basename, play_block, true, true);
	}
	for (auto const& span : spans) {
		if ((span.end - span.start) % play_block) {
			capture (span, span.basename + "-short", play_block, false, false);
		}
	}
	capture (spans[0], "smaller", static_block, true, false);

	// Switch back to the saved manual control values, then re-enable Play
	// and jump backwards. The full second pass must match the initial one.
	auto manual = [] (shared_ptr<GainControl> control, double value) {
		control->set_automation_state (Off);
		control->set_value (value, PBD::Controllable::NoGroup);
	};
	if (strip.pan_play ()) {
		track.pannable ()->set_automation_state (Off);
		if (strip.panner == "2in2out") {
			track.panner ()->set_position (.5);
			track.panner ()->set_width (strip.width);
		}
		track.panner ()->set_position (strip.position);
	}
	manual (track.gain_control (), strip.fader);
	manual (track.trim_control (), strip.trim);
	for (int i = 0; i < 8; ++i) {
		process (frames, play_block, nullptr);
	}
	capture (spans[0], "manual", play_block, true, false);
	if (strip.gain_curve != Curve::Off) {
		track.gain_control ()->set_automation_state (Play);
	}
	if (strip.trim_curve != Curve::Off) {
		track.trim_control ()->set_automation_state (Play);
	}
	if (strip.pan_play ()) {
		track.pannable ()->set_automation_state (Play);
		check_pan (track, strip);
	}
	capture (spans[0], "again", play_block, true, false);
}

// Independent check via the normal non-realtime exporter. Read the actual
// Voice ports, not a master bus or an intermediate processor. No normalization.
void export_ports (Session& s, AudioTrack& track, const Strip& strip, const Span& range)
{
	cout << "LATENCY " << s.worst_output_latency () << ' ' << s.worst_input_latency () << ' '
	     << track.playback_latency () << ' ' << s.worst_latency_preroll_buffer_size_ceil () << endl;
	auto handler = s.get_export_handler ();
	auto span = handler->add_timespan ();
	span->set_range (range.start, range.end);
	span->set_range_id ("strip");
	span->set_name ("strip");
	auto fmt = handler->add_format ();
	fmt->set_name ("Strip");
	fmt->set_type (ExportFormatBase::T_Sndfile);
	fmt->set_extension ("wav");
	fmt->set_format_id (ExportFormatBase::F_WAV);
	fmt->set_sample_format (ExportFormatBase::SF_Float);
	fmt->set_sample_rate (ExportFormatBase::SR_48);
	fmt->set_normalize (false);
	fmt->set_analyse (false);
	fmt->set_tag (false);
	auto channels = handler->add_channel_config ();
	channels->set_name (range.basename);
	check (track.output ()->n_ports ().n_audio () == strip.outputs, "Unexpected output count");
	for (unsigned c = 0; c < strip.outputs; ++c) {
		ComparableSharedPtr<PortExportChannel> channel (new PortExportChannel);
		channel->add_port (track.output ()->audio (c));
		channels->register_channel (channel);
	}
	auto filename = handler->add_filename ();
	filename->set_folder ("/job");
	filename->include_timespan = false;
	filename->include_channel_config = true;
	filename->set_channel_config (channels);
	filename->set_timespan (span);
	string path = "/job/" + range.basename + ".wav";
	check (filename->get_path (fmt) == path && !ifstream (path), "Bad export destination");
	check (handler->add_export_config (span, channels, fmt, filename, {}), "Bad export configuration");
	check (!handler->do_export (), "Cannot start export");
	auto status = s.get_export_status ();
	while (status->running ()) {
		g_usleep (10000);
	}
	status->finish (TRS_UI);
	check (!status->aborted () && !status->errors (), "Export failed");
}

void render (Session& s, const Strip& strip, const Span* ports)
{
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (!!track, "Missing Voice track");
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	if (ports) {
		cout << "TRACK " << track->id ().to_s () << endl;
		export_ports (s, *track, strip, *ports);
		return;
	}
	s.engine ().set_session (nullptr);
	s.butler ()->wait_until_finished ();
	PBD::Mutex::Lock lock (s.engine ().process_lock ());
	check (track->muted () == strip.muted, "Unexpected mute state");
	check_control (track->gain_control (), strip.gain_curve, strip.fader, false);
	check_control (track->trim_control (), strip.trim_curve, strip.trim, true);
	if (strip.outputs > 1) {
		auto shell = track->panner_shell ();
		auto pan = track->panner ();
		check (pan && shell->current_panner_uri () == uri (strip) && shell->bypassed () == strip.bypass
		       && shell->user_selected_panner_uri ().empty () == strip.use_default, "Unexpected saved panner");
		if (strip.pan_play ()) {
			check_pan (*track, strip);
		} else {
			check (pan->position () == float (strip.position)
			       && (strip.panner != "2in2out" || pan->width () == float (strip.width)), "Unexpected manual pan");
		}
	} else {
		check (!track->panner (), "Unexpected mono panner");
	}
	check (track->phase_control ()->size () == strip.channels, "Wrong phase mask size");
	for (unsigned c = 0; c < strip.channels; ++c) {
		check (track->phase_control ()->inverted (c) == (int (c) == strip.invert), "Unexpected phase mask");
	}
	cout << "TRACK " << track->id ().to_s () << endl;

	const unsigned block = strip.block_size ();
	Loan loan (s);
	BufferSet buffers;
	buffers.ensure_buffers (ChanCount (DataType::AUDIO, strip.outputs), block);
	MidiNoteTracker tracker;
	auto chunk = [&] (samplepos_t start, unsigned count, ofstream* output, unsigned keep = 0) {
		check (count && count <= block && keep <= count, "Out-of-bounds process block");
		// Native playlist read and Route::bounce_process. Skip disk I/O, include
		// main-outs so Delivery runs its real panner and copies its result back.
		buffers.set_count (ChanCount (DataType::AUDIO, strip.channels));
		check (!track->export_stuff (buffers, start, count, track->main_outs (), true, false, false, tracker),
		       "Native bounce failed");
		check (buffers.count ().n_audio () == strip.outputs, "Unexpected delivery width");
		if (!output) {
			return;
		}
		for (unsigned i = 0; i < (keep ? keep : count); ++i) {
			for (unsigned c = 0; c < strip.outputs; ++c) {
				auto sample = buffers.get_audio (c).data ()[i];
				output->write (reinterpret_cast<const char*> (&sample), sizeof (sample));
			}
		}
	};
	// Hold all controls fixed. Settle the engine's own trim, phase and mute
	// ramps on silence beyond the playlist before comparing static output.
	for (int i = 0; i < 8; ++i) {
		chunk (frames, block, nullptr);
	}
	if (strip.automated ()) {
		play (s, *track, strip, chunk);
		return;
	}
	// Compare every frame of a continuous pass with the independent port
	// export, including all inter-block boundaries, before testing subranges.
	ofstream timeline;
	timeline.exceptions (ios::badbit | ios::failbit);
	timeline.open ("timeline.f32", ios::binary);
	for (unsigned pos = 0; pos < frames; pos += block) {
		chunk (pos, min (block, frames - pos), &timeline);
	}
	timeline.close ();

	const array<int, 6> sizes = {1, 17, 61, 128, 3, 257};
	for (bool split : {false, true}) {
		ofstream out;
		out.exceptions (ios::badbit | ios::failbit);
		out.open (split ? "split.f32" : "whole.f32", ios::binary);
		for (auto range : {make_pair (0, 1024), make_pair (57, 1081), make_pair (12514, 13485), make_pair (15927, 16157)}) {
			if (!split) {
				cout << "RANGE " << range.first << ' ' << range.second << endl;
			}
			size_t i = 0;
			for (int pos = range.first; pos < range.second;) {
				int left = range.second - pos;
				int n = split ? min (sizes[i++ % sizes.size ()], left) : left;
				chunk (pos, n, &out);
				pos += n;
			}
		}
		out.close ();
	}
}

} // namespace

int main (int argc, char** argv)
{
	if (argc != 3 || Glib::get_current_dir () != "/job" || !ifstream (".strip-audio-synthetic")) {
		return 2;
	}
	const string stage = argv[1];
	const Strip* strip = nullptr;
	for (auto const& item : strips) {
		if (item.name == argv[2]) {
			strip = &item;
		}
	}
	const Span* ports = nullptr;
	for (auto const& span : spans) {
		if (stage == span.stage) {
			ports = &span;
		}
	}
	const bool make = stage == "create";
	const bool existing = bool (ifstream ("Base/Base.ardour"));
	if (!strip || (!make && stage != "render" && !ports) || (make ? existing : !existing)) {
		return 2;
	}
	SessionUtils::init ();
	Session* s = nullptr;
	int rc = 0;
	try {
		Config->set_setup_sidechain (false);
		if (strip->automated ()) {
			// A connected master adds 1/4 of a Dummy cycle of latency.
			// Its preroll shifts the grid even on a separate route.
			Config->set_auto_connect_standard_busses (false);
		}
		Config->set_input_auto_connect (ManualConnect);
		Config->set_output_auto_connect (ManualConnect);
		const unsigned block = strip->block_size ();
		auto engine = AudioEngine::create ();
		check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy missing");
		check (!engine->set_device_name ("Silence") && !engine->set_sample_rate (rate)
		       && !engine->set_buffer_size (block) && !engine->start (), "Cannot start Dummy");
		BusProfile profile;
		profile.master_out_channels = 2;
		s = new Session (*engine, "/job/Base", "Base", make ? &profile : nullptr);
		engine->set_session (s);
		check (s->sample_rate () == rate && s->get_block_size () == block, "Unexpected rate/block");
		if (make) {
			create (*s, *strip);
		} else {
			render (*s, *strip, ports);
		}
		cout << "PASS " << stage << endl;
	} catch (const exception& e) {
		cerr << "Strip reference: " << e.what () << endl;
		rc = 1;
	}
	if (s) {
		SessionUtils::unload_session (s);
	}
	SessionUtils::cleanup ();
	return rc;
}
