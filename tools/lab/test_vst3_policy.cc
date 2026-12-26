// SPDX-License-Identifier: GPL-3.0-or-later
// Native two-VST3 recall and offline automation test. No DSP stubs.
#include <dlfcn.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <limits>

#include "ardour/ardour.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/butler.h"
#include "ardour/interthread_info.h"
#include "ardour/linux_vst_support.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/plugin_manager.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/session.h"
#include "ardour/session_directory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "ardour/unknown_processor.h"
#include "ardour/vst3_plugin.h"
#include "test_ui.h"
#include "test_guard_vst3_trace.h"
#include "test_vst3_policy_probe.h"

#undef NDEBUG
#include <cassert>
int vstfx_init (void*) { return 0; }
void vstfx_destroy_editor (VSTState*) {}
void vstfx_exit () {}

using namespace ARDOUR;
using namespace Temporal;
using std::make_shared;
using std::shared_ptr;
using std::string;

static string const directory = "/test/Policy";
static string const target_id = "4441574C414247554152445653543332";
static string const neighbour_id = "4441574C414247554152445653543331";
static samplecnt_t const frames = 32768;
static samplepos_t const positions[] = {0, 4095, 4096, 16383, 16384, frames - 1};
static float const gains[] = {0.25f, 0.25f, 0.75f, 0.75f, 0.5f, 0.5f};

static shared_ptr<AutomationControl>
control (shared_ptr<PluginInsert> const& insert)
{
	auto c = insert->automation_control (Evoral::Parameter (PluginAutomation, 0, 0));
	assert (c && c->alist ());
	return c;
}

static void
set_gain (shared_ptr<PluginInsert> const& insert, float gain)
{
	control (insert)->set_value (gain, PBD::Controllable::NoGroup);
	auto vst = std::dynamic_pointer_cast<VST3Plugin> (insert->plugin ());
	assert (vst);
	vst->update_contoller_param ();
	assert (vst->get_parameter (0) == gain);
}

static void
seed (Session& session)
{
	auto track = session.new_audio_track (2, 2, nullptr, 1, "Dub", PresentationInfo::max_order).front ();
	SourceList sources;
	for (unsigned ch = 0; ch < 2; ++ch) {
		auto source = SourceFactory::createWritable (DataType::AUDIO, session,
		               session.session_directory ().sound_path () + (ch ? "/right.wav" : "/left.wav"), 48000);
		auto wav = std::dynamic_pointer_cast<SndFileSource> (source);
		std::vector<Sample> data (frames, ch ? -0.5f : 0.25f);
		assert (wav && wav->write (data.data (), frames) == frames);
		wav->flush ();
		wav->mark_immutable ();
		sources.push_back (source);
	}
	PBD::PropertyList props;
	props.add (Properties::name, string ("Signal"));
	props.add (Properties::start, timepos_t (0));
	props.add (Properties::length, timecnt_t (frames));
	auto clip = RegionFactory::create (sources, props);
	track->playlist ()->add_region (clip, timepos_t (0));

	auto add = [&] (string const& id, float value) {
		auto plugin = find_plugin (session, id, VST3);
		assert (plugin && plugin->unique_id () == id);
		auto pi = make_shared<PluginInsert> (session, *track, plugin);
		assert (!track->add_processor (pi, PreFader));
		set_gain (pi, value);
		return pi;
	};
	auto target = add (target_id, gains[0]);
	add (neighbour_id, 0.5f);
	auto c = control (target);
	assert (c->alist ()->empty ());
	for (unsigned i = 0; i < std::size (positions); ++i)
		c->alist ()->fast_simple_add (timepos_t (positions[i]), gains[i]);
	c->set_automation_state (Play);
}

static void
render (Session& session, AudioTrack& track, shared_ptr<PluginInsert> const& last,
        samplepos_t start = 0, samplecnt_t length = frames, string const& path = "/test/render.f32")
{
	assert (session.config.get_native_file_data_format () == FormatFloat);
	InterThreadInfo itt;
	SourceList sources;
	auto clip = session.write_one_track (track, start, start + length, false, sources, itt, last, true, false, true, "GuardPCM");
	assert (clip && sources.size () == 2);
	std::ofstream out (path, std::ios::binary);
	for (auto const& source : sources) {
		auto wav = std::dynamic_pointer_cast<SndFileSource> (source);
		std::vector<Sample> data (length);
		assert (wav && wav->read (data.data (), 0, length) == length);
		out.write (reinterpret_cast<char const*> (data.data ()), length * sizeof (Sample));
	}
	out.close ();
	assert (out);
}

static void
set_steps (shared_ptr<AutomationControl> const& c)
{
	float previous = 0.25f;
	c->alist ()->fast_simple_add (timepos_t (0), previous);
	auto step = [&] (samplepos_t relative, float value) {
		auto at = 8192 + relative;
		c->alist ()->fast_simple_add (timepos_t (at - 1), previous);
		c->alist ()->fast_simple_add (timepos_t (at), value);
		previous = value;
	};
	step (128, 0.75f);
	step (256, 0.375f);
	step (384, 0.625f);
	step (512, 0.5f);
	step (1024, 0.75f);
	step (1536, 0.25f);
	step (2048, 0.5f);
	step (4096, 0.75f);
	step (8192, 0.125f);
	step (12288, 0.625f);
	step (16384, 0.5f);
	step (16512, 0.875f);
	step (16640, 0.375f);
	c->alist ()->fast_simple_add (timepos_t (frames - 1), previous);
}

static void
set_ramp (shared_ptr<AutomationControl> const& c)
{
	// Continuous linear automation with corners both inside and between
	// buffers. Positions are relative to the first measured frame.
	auto point = [&] (samplepos_t relative, float value) {
		c->alist ()->fast_simple_add (timepos_t (8192 + relative), value);
	};
	point (-8192, 0.25f);
	point (0, 0.25f);
	point (128, 0.875f);
	point (256, 0.375f);
	point (541, 0.8125f);
	point (1024, 0.125f);
	point (4096, 0.75f);
	point (8192, 0.5f);
	point (12288, 0.125f);
	point (16384, 0.625f);
	point (16640, 0.25f);
	point (24575, 0.25f);
}

static void
set_ramp_action (shared_ptr<PluginInsert> const& target, string const& action)
{
	auto c = control (target);
	bool const play = action != "gui-off" && action != "preset-off";
	if (c->automation_playback () != play) c->set_automation_state (play ? Play : Off);
	if (action == "preset" || action == "preset-off" || action == "match") {
		bool const match = action == "match";
		auto record = target->plugin ()->preset_by_label (match ? "Start" : "Loud");
		assert (record && record->user && record->valid && target->load_preset (*record));
		assert (target->plugin ()->get_parameter (0) == (match ? 0.25f : 0.9375f));
	}
	assert (c->automation_playback () == play && c->alist ()->size () == 12);
}

// Chain and target use the same live automation. Raw and neighbour bypass
// the target. Stopping at the target leaves the neighbour entirely untouched.
static void
run_blocks (Session& session, AudioTrack& track, shared_ptr<PluginInsert> const& target,
            shared_ptr<PluginInsert> const& neighbour, string const& phase)
{
	auto c = control (target);
	c->set_automation_state (Off);
	if (phase == "ramp-presets") {
		for (bool loud : {false, true}) {
			set_gain (target, loud ? 0.9375f : 0.25f);
			auto record = target->plugin ()->save_preset (loud ? "Loud" : "Start");
			assert (record.valid && record.user && record.uri.find ("VST3-S:") == 0);
		}
		return;
	}
	bool const ramp = phase.rfind ("ramp-", 0) == 0;
	c->alist ()->clear ();
	if (ramp) set_ramp (c);
	else set_steps (c);
	c->set_automation_state (Play);
	assert (c->automation_playback () && c->alist ()->size () == (ramp ? 12 : 28));

	bool const bypass = phase == "blocks-raw" || phase == "blocks-neighbour" || phase == "ramp-bypass";
	bool const full = ramp || phase == "blocks-chain" || phase == "blocks-neighbour";
	if (bypass) target->deactivate ();
	assert (target->enabled () == !bypass);
	// Resolve a test-only hook on the already loaded synthetic module.
	auto handle = dlopen ("/test/vst3/PointsV3.vst3/Contents/x86_64-linux/PointsV3.so", RTLD_NOW | RTLD_NOLOAD);
	assert (handle);
	auto capture = reinterpret_cast<CaptureBlocks> (dlsym (handle, "policy_capture"));
	assert (capture);
	// Settle the track's start-up gain ramp before comparing exact PCM.
	// Keep the pre-roll away from all programmed transitions.
	render (session, track, full ? neighbour : target, 1, 8191, "/test/preroll.f32");
	std::ifstream plan (ramp ? "/test/ramp-plan" : "/test/block-plan");
	std::ofstream report ("/test/" + phase + ".trace");
	report.precision (std::numeric_limits<float>::max_digits10);
	samplepos_t start;
	samplecnt_t length;
	unsigned i = 0;
	while (plan >> start >> length) {
		assert (start > 0 && length > 0 && length <= frames - start);
		BlockTrace result {};
		if (ramp) {
			string action;
			assert (plan >> action);
			if (!bypass) {
				set_ramp_action (target, action);
				result.gui_edit = action == "gui" || action == "gui-off";
				result.interpolate = phase == "ramp-linear";
			}
		}
		capture (&result);
		render (session, track, full ? neighbour : target, start, length,
		        "/test/" + phase + "-" + std::to_string (i) + ".f32");
		capture (nullptr);
		assert (result.gui_edit == result.edit_sent);
		report << i << ' ' << result.used << '\n';
		assert (result.used <= std::size (result.blocks));
		for (unsigned j = 0; j < result.used; ++j) {
			auto const& block = result.blocks[j];
			report << block.frames << ' ' << block.initial << ' ' << block.count;
			assert (static_cast<unsigned> (block.count) <= std::size (block.points));
			for (int k = 0; k < block.count; ++k)
				report << ' ' << block.points[k].offset << ' ' << block.points[k].value;
			report << '\n';
		}
		assert (neighbour->enabled () && neighbour->plugin ()->get_parameter (0) == 0.5f);
		++i;
	}
	report.close ();
	assert (i && plan.eof () && report);
	dlclose (handle);
}

static void
exercise (Session& session, string const& phase, string const& snapshot)
{
	session.butler ()->wait_until_finished ();
	if (phase == "seed") seed (session);
	auto track = std::dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Dub"));
	assert (track);
	bool const missing = phase == "missing" || phase == "again";
	assert (track->unknown_processors ().size () == static_cast<unsigned> (missing));
	shared_ptr<PluginInsert> target, neighbour;
	for (unsigned i = 0;; ++i) {
		auto proc = track->nth_processor (i);
		if (!proc) break;
		auto pi = std::dynamic_pointer_cast<PluginInsert> (proc);
		if (!pi) continue;
		auto id = pi->plugin ()->unique_id ();
		if (id == target_id) target = pi;
		else if (id == neighbour_id) neighbour = pi;
		else assert (false);
	}
	assert (neighbour && neighbour->enabled () && bool (target) == !missing);
	float const expected = phase == "again" ? 0.25f : 0.5f;
	assert (neighbour->plugin ()->get_parameter (0) == expected);
	if (phase.rfind ("blocks-", 0) == 0 || phase.rfind ("ramp-", 0) == 0) {
		assert (target && target->enabled ());
		run_blocks (session, *track, target, neighbour, phase);
		session.butler ()->wait_until_finished ();
		return; // Never save the temporary automation or bypass changes.
	}
	if (missing) {
		set_gain (neighbour, phase == "missing" ? 0.25f : 0.5f);
		render (session, *track, neighbour);
	} else {
		bool const bypassed = phase == "dry" || phase == "enable";
		assert (target->enabled () == !bypassed);
		auto c = control (target);
		assert (c->automation_playback () && c->alist ()->size () == std::size (positions));
		for (unsigned i = 0; i < std::size (positions); ++i)
			assert (c->alist ()->eval (timepos_t (positions[i])) == gains[i]);
		if (phase == "disable") {
			assert (target->plugin ()->get_parameter (0) == gains[0]);
			target->deactivate ();
		}
		if (phase == "enable") target->activate ();
		if (phase == "wet" || phase == "dry") render (session, *track, neighbour);
	}
	assert (!session.save_state (snapshot));
	session.butler ()->wait_until_finished ();
}

int
main (int argc, char** argv)
{
	assert (argc == 4 && std::filesystem::current_path () == "/test");
	assert (std::getenv ("HOME") && string (std::getenv ("HOME")) == "/test/home");
	assert (std::getenv ("XDG_CONFIG_HOME") && string (std::getenv ("XDG_CONFIG_HOME")) == "/test/config");
	string const phase = argv[1];
	trace_guard ("driver.start");
	assert (ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "VST3 policy", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		Config->set_use_lxvst (false);
		Config->set_use_vst3 (true);
		Config->set_plugin_path_vst3 ("/test/vst3");
		auto& manager = PluginManager::instance ();
		assert (!PluginManager::vst3_scanner_bin_path.empty ());
		manager.refresh (phase != "scan");
		trace_guard ("driver.catalog");
		assert (manager.vst3_plugin_info ().size () == 2);
		if (phase != "scan") {
			BusProfile profile;
			profile.master_out_channels = 2;
			Session s (*engine, directory, argv[2], phase == "seed" ? &profile : nullptr);
			exercise (s, phase, argv[3]);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "POLICY_OK " << phase << std::endl;
}
