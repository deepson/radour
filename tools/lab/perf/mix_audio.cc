// SPDX-License-Identifier: GPL-3.0-or-later
// Private worker for mix_audio.py. The only possible input is /job/Base in
// the synthetic namespace. Never load a supplied user session here.
#include <fstream>
#include <glibmm/miscutils.h>
#include <iostream>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#include "common.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/butler.h"
#include "ardour/export_channel_configuration.h"
#include "ardour/export_filename.h"
#include "ardour/export_format_specification.h"
#include "ardour/export_handler.h"
#include "ardour/export_status.h"
#include "ardour/export_timespan.h"
#include "ardour/gain_control.h"
#include "ardour/pannable.h"
#include "ardour/panner.h"
#include "ardour/panner_shell.h"
#include "ardour/phase_control.h"
#include "ardour/playlist.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/session_directory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"

using namespace ARDOUR;
using namespace Temporal;
using namespace std;

namespace {
constexpr unsigned block = 4096;
constexpr unsigned rate = 48000;
constexpr unsigned frames = 16384;

void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

template<typename List>
auto only (List items)
{
	check (items.size () == 1 && items.front (), "Cannot create route");
	return items.front ();
}

void patch (shared_ptr<Route> from, unsigned output, shared_ptr<Route> to, unsigned input)
{
	auto src = from->output ()->audio (output);
	auto dst = to->input ()->audio (input);
	check (src && dst && !src->connected_to (dst.get ()) && !src->connect (dst.get ())
	       && src->connected_to (dst.get ()), "Cannot patch " + from->name () + " to " + to->name ());
}

void wire (shared_ptr<Route> from, shared_ptr<Route> to)
{
	unsigned src = from->output ()->n_ports ().n_audio ();
	unsigned dst = to->input ()->n_ports ().n_audio ();
	check (src && dst, "Missing ports");
	for (unsigned c = 0; c < dst; ++c) {
		patch (from, c % src, to, c);
	}
}

void pan (shared_ptr<Route> route, const string& kind, double position, double width = 1.)
{
	auto shell = route->panner_shell ();
	auto uri = "http://ardour.org/plugin/panner_" + kind;
	shell->select_panner_by_uri (uri);
	auto p = route->panner ();
	check (p && shell->current_panner_uri () == uri, "Unexpected panner");
	if (kind == "2in2out") {
		p->set_width (width);
	}
	p->set_position (position);
}

void levels (shared_ptr<Route> route, double trim, double gain, int invert = -1)
{
	route->trim_control ()->set_value (trim, PBD::Controllable::NoGroup);
	route->gain_control ()->set_value (gain, PBD::Controllable::NoGroup);
	if (invert >= 0) {
		route->phase_control ()->set_phase_invert (invert, true);
	}
}

shared_ptr<AudioTrack> add_track (Session& s, const string& name, unsigned channels, unsigned outputs, int seed)
{
	auto track = only (s.new_audio_track (channels, outputs, nullptr, 1, name, PresentationInfo::max_order, Normal, false));
	SourceList sources;
	for (unsigned c = 0; c < channels; ++c) {
		auto path = s.session_directory ().sound_path () + "/" + name + to_string (c) + ".wav";
		auto source = SourceFactory::createWritable (DataType::AUDIO, s, path, rate);
		auto file = dynamic_pointer_cast<SndFileSource> (source);
		check (!!file, "Cannot create PCM file");
		vector<Sample> samples (frames);
		int salt = seed * 2 + int (c);
		for (int i = 0; i < int (samples.size ()); ++i) {
			samples[i] = ((i * (173 + salt * 19) + 199 * salt) % 991 - 495) / 2048.f;
			if ((i + 17 * salt) % 257 == 0) {
				samples[i] = salt % 2 ? -.8125f : .75f;
			}
		}
		check (file->write (samples.data (), samples.size ()) == samplecnt_t (samples.size ()), "Short write");
		file->flush ();
		file->mark_immutable ();
		sources.push_back (source);
	}
	PBD::PropertyList props;
	props.add (Properties::name, name);
	props.add (Properties::start, timepos_t (7 * seed));
	props.add (Properties::length, timecnt_t (16000));
	auto region = dynamic_pointer_cast<AudioRegion> (RegionFactory::create (sources, props));
	check (!!region, "Cannot create clip");
	region->set_fade_in_active (false);
	region->set_fade_out_active (false);
	track->playlist ()->add_region (region, timepos_t (seed * 11));
	return track;
}

void automate (shared_ptr<AutomationControl> control, double a, double b)
{
	auto list = control->alist ();
	check (list && list->empty () && list->set_interpolation (Evoral::ControlList::Linear), "Bad list");
	for (int at : {0, 503, 4095, 4096, 6117, 12071, 15020}) {
		list->fast_simple_add (timepos_t (at), a);
		swap (a, b);
	}
	control->set_automation_state (Play);
}

void create (Session& s, const string& kind)
{
	s.config.set_default_time_domain (AudioTime);
	auto master = s.master_out ();
	check (!!master && !s.monitor_out (), "Expected Master without monitor");
	bool mono = kind == "mono";
	unsigned n = mono ? 1 : 2;
	auto zinc = add_track (s, "Zinc", 1, n, 1);
	auto amber = add_track (s, "Amber", n, n, 2);
	auto moss = add_track (s, "Moss", n, n, 3);
	auto quiet = add_track (s, "Quiet", n, n, 4);
	add_track (s, "Away", 2, 2, 5);
	levels (zinc, .875, 1.15);
	levels (amber, 1.2, .75, 0);
	levels (moss, .97, .8125);
	quiet->mute_control ()->set_value (1., PBD::Controllable::NoGroup);
	if (!mono) {
		pan (zinc, "1in2out", .3125);
		pan (amber, "balance", .75);
		pan (moss, "2in2out", .375, -.625);
	}
	auto sum = master;
	const bool mute_group = kind == "muted";
	if (kind != "direct") {
		sum = only (s.new_audio_route (n, n, nullptr, 1, "Group", PresentationInfo::AudioBus, PresentationInfo::max_order));
		levels (sum, .875, 1.125, n - 1);
		if (!mono) {
			pan (sum, "balance", .625);
		}
		levels (master, 1.25, .75, 0);
		if (kind == "bridge") {
			auto bridge = only (s.new_audio_route (2, 2, nullptr, 1, "Bridge", PresentationInfo::AudioBus, PresentationInfo::max_order));
			levels (bridge, 1., .8125);
			wire (sum, bridge);
			wire (zinc, bridge);
			wire (bridge, master);
			wire (moss, master);
			// One stereo source has both outputs feeding the left input.
			// Connect R first to distinguish registration from patch order.
			patch (amber, 1, sum, 0);
		} else {
			wire (sum, master);
		}
		if (mute_group) {
			sum->mute_control ()->set_value (1., PBD::Controllable::NoGroup);
			wire (zinc, master);
		}
	}
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	// Patch in a different order from both track creation and lexical order.
	wire (moss, sum);
	wire (quiet, sum);
	wire (amber, sum);
	wire (zinc, sum);
	s.set_session_extents (timepos_t (0), timepos_t (frames));
	auto deadline = g_get_monotonic_time () + 5000000;
	while (g_get_monotonic_time () < deadline) {
		{
			PBD::Mutex::Lock lock (s.engine ().process_lock ());
			if (quiet->muted () && sum->muted () == mute_group) {
				break;
			}
		}
		g_usleep (1000);
	}
	s.engine ().set_session (nullptr);
	s.butler ()->wait_until_finished ();
	check (quiet->muted () && sum->muted () == mute_group, "Mute did not settle");
	if (kind == "play") {
		automate (zinc->gain_control (), .375, 1.125);
		automate (sum->trim_control (), .8125, 1.25);
		automate (sum->pannable ()->pan_azimuth_control, .25, .9375);
		sum->pannable ()->set_automation_state (Play);
		automate (master->gain_control (), .75, .3125);
	}
	check (!s.save_state (""), "Cannot save session");
}

struct Span {
	string name;
	unsigned start;
	unsigned end;
};

const Span spans[] = {
	{"whole", 0, frames},
	{"again", 0, frames},
	{"seek", 2817, 12547},
	{"tail", 12283, 16311},
};

// Export the actual route output ports, plus the feeder outputs and the
// internal input sum for diagnostics, all on the same transport pass.
void export_ports (Session& s, const Span& range)
{
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	auto master = s.master_out ();
	auto group = s.route_by_name ("Group");
	check (master && s.master_volume () && !s.monitor_out (), "Unexpected Master setup");
	auto handler = s.get_export_handler ();
	auto span = handler->add_timespan ();
	span->set_range (range.start, range.end);
	span->set_range_id ("mix");
	span->set_name ("mix");
	auto fmt = handler->add_format ();
	fmt->set_name ("Mix");
	fmt->set_type (ExportFormatBase::T_Sndfile);
	fmt->set_extension ("wav");
	fmt->set_format_id (ExportFormatBase::F_WAV);
	fmt->set_sample_format (ExportFormatBase::SF_Float);
	fmt->set_sample_rate (ExportFormatBase::SR_48);
	fmt->set_normalize (false);
	fmt->set_analyse (false);
	fmt->set_tag (false);
	auto include = [&] (shared_ptr<Route> route, bool input = false) {
		check (!!route, "Missing route");
		auto io = input ? route->input () : route->output ();
		auto n = io->n_ports ().n_audio ();
		string name = range.name + "-" + route->name () + (input ? "-in" : "");
		check (n > 0 && n <= 2 && !io->n_ports ().n_midi (), "Unexpected ports");
		auto channels = handler->add_channel_config ();
		channels->set_name (name);
		for (unsigned c = 0; c < n; ++c) {
			ComparableSharedPtr<PortExportChannel> channel (new PortExportChannel);
			channel->add_port (io->audio (c));
			channels->register_channel (channel);
		}
		auto filename = handler->add_filename ();
		filename->set_folder ("/job");
		filename->include_timespan = false;
		filename->include_channel_config = true;
		filename->set_channel_config (channels);
		filename->set_timespan (span);
		string path = "/job/" + name + ".wav";
		check (filename->get_path (fmt) == path && !ifstream (path), "Bad export destination");
		check (handler->add_export_config (span, channels, fmt, filename, {}), "Bad export configuration");
		cout << "OUTPUT " << name << ' ' << route->id ().to_s () << ' ' << n << ' ' << route->playback_latency () << endl;
	};
	include (master);
	include (master, true);
	if (group) {
		include (group);
		include (group, true);
	}
	if (auto bridge = s.route_by_name ("Bridge")) {
		include (bridge);
		include (bridge, true);
	}
	for (auto track : {"Zinc", "Amber", "Moss", "Quiet", "Away"}) {
		include (s.route_by_name (track));
	}
	cout << "VOLUME " << Config->get_use_master_volume () << ' ' << master->volume_applies_to_output ()
	     << ' ' << s.master_volume ()->get_value () << endl;
	cout << "LATENCY " << s.worst_output_latency () << ' ' << s.worst_input_latency () << ' '
	     << s.worst_latency_preroll_buffer_size_ceil () << endl;
	check (!handler->do_export (), "Cannot start export");
	auto status = s.get_export_status ();
	while (status->running ()) {
		g_usleep (10000);
	}
	status->finish (TRS_UI);
	check (!status->aborted () && !status->errors (), "Export failed");
}
} // namespace

int main (int argc, char** argv)
{
	if (argc != 3 || Glib::get_current_dir () != "/job" || !ifstream (".mix-audio-synthetic")) {
		return 2;
	}
	const string stage = argv[1];
	const string kind = argv[2];
	const Span* range = nullptr;
	for (auto const& span : spans) {
		if (stage == span.name) {
			range = &span;
		}
	}
	const bool make = stage == "create";
	if ((kind != "direct" && kind != "bus" && kind != "mono" && kind != "play"
	     && kind != "bridge" && kind != "muted" && kind != "reordered")
	    || (!make && !range) || (make && kind == "reordered") || make == bool (ifstream ("Base/Base.ardour"))) {
		return 2;
	}
	SessionUtils::init ();
	Session* s = nullptr;
	int rc = 0;
	try {
		Config->set_setup_sidechain (false);
		Config->set_auto_connect_standard_busses (false);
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
			create (*s, kind);
		} else {
			export_ports (*s, *range);
		}
		cout << "PASS " << stage << endl;
	} catch (const exception& e) {
		cerr << "Mix reference: " << e.what () << endl;
		rc = 1;
	}
	if (s) {
		SessionUtils::unload_session (s);
	}
	SessionUtils::cleanup ();
	return rc;
}
