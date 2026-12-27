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
#include "ardour/audio_buffer.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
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
const unsigned block = 1024;
const unsigned rate = 48000;
const unsigned frames = 16384;

void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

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
};

const Strip strips[] = {
	{"mono", 1, 2, "1in2out", .3125, 0, 1.25, .625, 0},
	{"balance", 2, 2, "balance", .75, 0, .875, 1.125, 1},
	{"width", 2, 2, "2in2out", .4375, -.625, 1.125, .75, 0},
	{"muted", 2, 2, "balance", .75, 0, .875, 1.125, 1, true},
	{"decimal", 2, 2, "2in2out", .6031, .5937, .81723, 1.07321, -1},
	{"default", 2, 2, "balance", .5, 0, 1., 1., -1, false, false, true},
	{"bypass", 2, 2, "balance", .25, 0, 1.625, 1.25, -1, false, true},
	{"direct", 1, 1, "", 0, 0, .625, .4375, 0},
};

string uri (const Strip& strip)
{
	return "http://ardour.org/plugin/panner_" + strip.panner;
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
	track.playlist ()->add_region (region, timepos_t (13));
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

// Independent check via the normal non-realtime exporter. Read the actual
// Voice ports, not a master bus or an intermediate processor. No normalization.
void export_ports (Session& s, AudioTrack& track, const Strip& strip)
{
	auto handler = s.get_export_handler ();
	auto span = handler->add_timespan ();
	span->set_range (0, frames);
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
	channels->set_name ("ports");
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
	check (filename->get_path (fmt) == "/job/ports.wav" && !ifstream ("ports.wav"), "Bad export destination");
	check (handler->add_export_config (span, channels, fmt, filename, {}), "Bad export configuration");
	check (!handler->do_export (), "Cannot start export");
	auto status = s.get_export_status ();
	while (status->running ()) {
		g_usleep (10000);
	}
	status->finish (TRS_UI);
	check (!status->aborted () && !status->errors (), "Export failed");
}

void render (Session& s, const Strip& strip, bool ports)
{
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (!!track, "Missing Voice track");
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	if (ports) {
		cout << "TRACK " << track->id ().to_s () << endl;
		export_ports (s, *track, strip);
		return;
	}
	s.engine ().set_session (nullptr);
	s.butler ()->wait_until_finished ();
	PBD::Mutex::Lock lock (s.engine ().process_lock ());
	check (track->muted () == strip.muted, "Unexpected mute state");
	// PBD::Controllable::set_state reads the XML text into a float.
	check (track->trim_control ()->get_value () == float (strip.trim)
	       && track->gain_control ()->get_value () == float (strip.fader), "Unexpected saved trim or fader");
	if (strip.outputs > 1) {
		auto shell = track->panner_shell ();
		auto pan = track->panner ();
		check (pan && shell->current_panner_uri () == uri (strip) && shell->bypassed () == strip.bypass
		       && shell->user_selected_panner_uri ().empty () == strip.use_default
		       && pan->position () == float (strip.position)
		       && (strip.panner != "2in2out" || pan->width () == float (strip.width)), "Unexpected saved panner");
	} else {
		check (!track->panner (), "Unexpected mono panner");
	}
	check (track->phase_control ()->size () == strip.channels, "Wrong phase mask size");
	for (unsigned c = 0; c < strip.channels; ++c) {
		check (track->phase_control ()->inverted (c) == (int (c) == strip.invert), "Unexpected phase mask");
	}
	cout << "TRACK " << track->id ().to_s () << endl;

	Loan loan (s);
	BufferSet buffers;
	buffers.ensure_buffers (ChanCount (DataType::AUDIO, strip.outputs), block);
	MidiNoteTracker tracker;
	auto chunk = [&] (samplepos_t start, unsigned count, ofstream* output) {
		check (count && count <= block, "Out-of-bounds process block");
		// Native playlist read and Route::bounce_process. Skip disk I/O, include
		// main-outs so Delivery runs its real panner and copies its result back.
		buffers.set_count (ChanCount (DataType::AUDIO, strip.channels));
		check (!track->export_stuff (buffers, start, count, track->main_outs (), true, false, false, tracker),
		       "Native bounce failed");
		check (buffers.count ().n_audio () == strip.outputs, "Unexpected delivery width");
		if (!output) {
			return;
		}
		for (unsigned i = 0; i < count; ++i) {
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
	const bool make = stage == "create";
	const bool existing = bool (ifstream ("Base/Base.ardour"));
	if (!strip || (!make && stage != "render" && stage != "export") || (make ? existing : !existing)) {
		return 2;
	}
	SessionUtils::init ();
	Session* s = nullptr;
	int rc = 0;
	try {
		Config->set_setup_sidechain (false);
		Config->set_input_auto_connect (ManualConnect);
		Config->set_output_auto_connect (ManualConnect);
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
			render (*s, *strip, stage == "export");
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
