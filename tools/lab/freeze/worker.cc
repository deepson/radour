// SPDX-License-Identifier: GPL-3.0-or-later
// Private worker. The launcher creates the dry session and reopens only a checked copy.
#include <algorithm>
#include <cerrno>
#include <cmath>
#include <cstring>
#include <iostream>
#include <stdexcept>
#include <sys/stat.h>
#include <unistd.h>
#include <glibmm/checksum.h>
#include <glibmm/miscutils.h>
#include <sndfile.h>

#include "ardour/amp.h"
#include "ardour/ardour.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_track.h"
#include "ardour/audio_track_freeze.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/butler.h"
#include "ardour/plugin.h"
#include "ardour/plugin_manager.h"
#include "ardour/send.h"
#include "ardour/io.h"
#include "ardour/midi_state_tracker.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/process_thread.h"
#include "ardour/region_factory.h"
#include "ardour/session.h"
#include "ardour/session_directory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "test_ui.h"
#include "isolate.h"
#include "incremental.h"

using namespace ARDOUR;
using namespace Temporal;
using namespace std;

namespace {
using Freeze = AudioTrackFreeze;
using Status = Freeze::Status;
using Action = Freeze::Action;

void
check (bool ok, string const& why)
{
	if (!ok) {
		throw runtime_error (why);
	}
}

template <typename T>
void
report (string const& key, T const& value)
{
	cout << "D5 " << key << " " << value << endl;
}

void
detach (Session& session)
{
	check (session.butler (), "Missing Butler. Check the build and Session header");
	session.engine ().set_session (nullptr);
	session.butler ()->wait_until_finished ();
}

void
create_dry (Session& session, bool gains)
{
	auto tracks = session.new_audio_track (2, 2, nullptr, 1, "Speaker", PresentationInfo::max_order);
	check (tracks.size () == 1, "Cannot create Speaker");
	detach (session);
	SourceList sources;
	for (int c = 0; c < 2; ++c) {
		auto path = session.session_directory ().sound_path () + "/take" + to_string (c) + ".wav";
		auto source = SourceFactory::createWritable (DataType::AUDIO, session, path, 48000);
		auto file = dynamic_pointer_cast<SndFileSource> (source);
		check (bool (file), "Cannot create take");
		vector<Sample> samples (8192);
		for (size_t i = 0; i < samples.size (); ++i) {
			samples[i] = .25 * sin (.057 * i * (c + 1)) + (i % 251 == 0 ? .7 : 0.);
		}
		check (file->write (samples.data (), samples.size ()) == samplecnt_t (samples.size ()), "Short source write");
		file->flush ();
		file->mark_immutable ();
		sources.push_back (source);
	}

	auto playlist = tracks.front ()->playlist ();
	samplepos_t pos = 13;
	playlist->freeze ();
	for (int i = 0; i < 500; ++i) {
		PBD::PropertyList props;
		props.add (Properties::name, string ("Phrase ") + to_string (i));
		props.add (Properties::start, timepos_t (7 * i));
		props.add (Properties::length, timecnt_t (211));
		auto region = dynamic_pointer_cast<AudioRegion> (RegionFactory::create (sources, props));
		check (bool (region), "Cannot create region");
		if (!i) {
			region->set_scale_amplitude (.8f);
		} else if (gains && (i == 1 || i == 400 || i == 462 || i == 499)) {
			region->set_scale_amplitude (i == 462 ? .25f : .5f);
		}
		playlist->add_region (region, timepos_t (pos));
		pos += 211 + ((i % 3) ? 0 : 79);
	}
	playlist->thaw ();
	session.set_session_extents (timepos_t (0), timepos_t (pos));
	session.butler ()->wait_until_finished ();
	check (!session.save_state (""), "Failed to write dry session");
	report ("end", pos);
}

shared_ptr<PluginInsert>
add (Session& session, AudioTrack& track, PluginInfoList const& plugins, string const& uri)
{
	auto item = find_if (plugins.begin (), plugins.end (), [&] (auto const& info) { return info->unique_id == uri; });
	check (item != plugins.end (), "Missing bundled ACE");
	auto plugin = (*item)->load (session);
	check (bool (plugin), "Cannot load bundled ACE");
	auto insert = make_shared<PluginInsert> (session, track, plugin);
	check (track.add_processor (insert, PreFader) == 0, "Cannot add ACE");
	insert->enable (true);
	return insert;
}

using Inserts = vector<shared_ptr<PluginInsert>>;

void
output (int fd, vector<Sample> const& pcm)
{
	// Never open a caller-selected pathname. The parent owns a fresh anonymous file.
	struct stat st {};
	check (!fstat (fd, &st) && S_ISREG (st.st_mode) && st.st_uid == geteuid () &&
	       !st.st_nlink && !st.st_size && lseek (fd, 0, SEEK_CUR) == 0, "Unsafe WAV descriptor");
	SF_INFO info {};
	info.channels = 2;
	info.samplerate = 48000;
	info.format = SF_FORMAT_WAV | SF_FORMAT_FLOAT;
	auto file = sf_open_fd (fd, SFM_WRITE, &info, SF_FALSE);
	check (file, "Cannot open output WAV");
	sf_command (file, SFC_SET_ADD_PEAK_CHUNK, nullptr, SF_FALSE);
	sf_count_t const frames = pcm.size () / 2;
	auto wrote = sf_writef_float (file, pcm.data (), frames);
	int const closed = sf_close (file);
	check (wrote == frames && !closed && !fsync (fd), "Short WAV write");
	check (lseek (fd, 0, SEEK_SET) == 0, "Cannot rewind WAV");
	info = {};
	vector<Sample> actual (pcm.size ());
	file = sf_open_fd (fd, SFM_READ, &info, SF_FALSE);
	check (file, "Cannot reopen WAV");
	auto read = sf_readf_float (file, actual.data (), frames);
	int const done = sf_close (file);
	check (!done && read == frames && info.frames == frames && info.channels == 2 &&
	       info.samplerate == 48000 && info.format == (SF_FORMAT_WAV | SF_FORMAT_FLOAT) &&
	       !memcmp (pcm.data (), actual.data (), pcm.size () * sizeof (Sample)), "WAV readback mismatch");
	Glib::Checksum digest (Glib::Checksum::CHECKSUM_SHA256);
	digest.update (reinterpret_cast<guchar const*> (pcm.data ()), pcm.size () * sizeof (Sample));
	report ("pcm", digest.get_string ());
}

struct Loan {
	ProcessThread* thread;
	explicit Loan (Session& session) : thread (session.engine ().main_thread ()) {
		check (!ProcessThread::have_thread_buffers (), "Thread buffers already in use");
		thread->get_buffers ();
	}
	~Loan () { thread->drop_buffers (); }
};

// The reference runs once, in another process with freshly loaded processors.
// For the cached signal, only the explicitly requested suffix may run here.
vector<Sample>
collect (AudioTrack& track, Inserts const& inserts, Freeze::Request const& req, Freeze::Audio const* hit, bool chain)
{
	Loan loan (track.session ());
	BufferSet buffers;
	buffers.ensure_buffers (track.n_channels (), req.block);
	buffers.set_count (track.n_channels ());
	MidiNoteTracker tracker;
	if (!hit && !req.prefix.empty ()) {
		// Freeze assumes a settled unity trim. No ACE sees this silence.
		for (int i = 0; i < 32; ++i) {
			buffers.silence (req.block, 0);
			track.trim ()->run (buffers, 0, req.block, 1., req.block, true);
		}
	}
	auto const end = req.end + req.tail;
	vector<Sample> pcm (end * 2);
	uint64_t suffix_calls = 0;
	for (samplepos_t pos = 0; pos < end; pos += req.block) {
		auto n = min<samplecnt_t> (req.block, end - pos);
		if (!hit) {
			// A null endpoint with include_endpoint=false reads the native
			// playlist including clip gain and fades, before any track DSP.
			auto endpoint = req.prefix.empty () ? nullptr : inserts.at (req.prefix.size () - 1);
			check (!track.export_stuff (buffers, pos, n, endpoint, bool (endpoint), false, true, tracker),
			       "Native bounce failed");
		} else {
			for (unsigned int c = 0; c < 2; ++c) {
				buffers.get_audio (c).read_from ((*hit)[c].data () + pos, n);
			}
			if (chain) {
				for (size_t i = req.prefix.size (); i < inserts.size (); ++i) {
					inserts[i]->run (buffers, pos, pos + n, 1., n, true);
					++suffix_calls;
				}
			}
		}
		for (int c = 0; c < 2; ++c) {
			auto data = buffers.get_audio (c).data ();
			for (samplecnt_t i = 0; i < n; ++i) {
				check (isfinite (data[i]), "Non-finite PCM");
				pcm[(pos + i) * 2 + c] = data[i];
			}
		}
	}
	report ("suffix_blocks", suffix_calls);
	return pcm;
}

// Inspect the whole recipe, including inserts outside the chosen prefix.
void
validate_route (Inserts const& inserts, bool has_expander = true)
{
	if (has_expander) {
		auto detector = inserts.front ()->automation_control (Evoral::Parameter (PluginAutomation, 0, 9));
		check (detector && detector->get_value () == 0 && detector->automation_state () == Off, "Active detector");
	}
	for (auto const& insert : inserts) {
		check (insert->configured () && insert->active () && insert->enabled () &&
		       insert->input_streams () == ChanCount (DataType::AUDIO, 2) &&
		       insert->output_streams () == ChanCount (DataType::AUDIO, 2) &&
		       !insert->has_sidechain () && !insert->custom_cfg () && !insert->thru_map ().n_total () &&
		       !insert->effective_latency () && !insert->user_latency () && !insert->plugin_latency (),
		       "Unexpected ACE configuration");
		for (auto const& map : {insert->input_map (), insert->output_map ()}) {
			check (map.n_total () == 2 && map.get (DataType::AUDIO, 0) == 0 &&
			       map.get (DataType::AUDIO, 1) == 1, "Expected a stereo identity map");
		}
	}
}

void
negative (Freeze& cache, Freeze::Request const& req, PluginInsert& expander, string const& mode)
{
	if (mode == "sidechain") {
		auto detector = expander.automation_control (Evoral::Parameter (PluginAutomation, 0, 9));
		check (bool (detector), "Missing detector");
		detector->set_value (1., PBD::Controllable::NoGroup);
	} else {
		ChanMapping swapped;
		swapped.set (DataType::AUDIO, 0, 1);
		swapped.set (DataType::AUDIO, 1, 0);
		expander.set_input_map (0, swapped);
	}
	auto refused = cache.render (req, Action::Freeze);
	check (refused.status == Status::Refused && !refused.audio && !refused.dsp_calls, "Unsafe route accepted");
	report ("refused", refused.reason);
}

void
run_copy (Session& session, string const& mode, unsigned int count, unsigned int tail, long cancel_after, int out_fd, D5::Edit const& edit)
{
	detach (session);
	auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Speaker"));
	check (track && track->n_channels ().n_audio () == 2 && session.sample_rate () == 48000, "Expected stereo Speaker");
	auto regions = track->playlist ()->region_list ();
	bool const split = mode == "fx-split" || mode == "fx-split-playlist";
	bool const baked = split || mode == "fx-baked" || mode == "fx-playlist";
	bool const opened = mode.find ("fx-") == 0 && mode != "fx-save";
	check (regions && regions->size () == (split ? 4 : (baked ? 1 : 500)), "Incomplete Speaker playlist");
	report ("regions", regions->size ());
	if (mode == "playlist") {
		unsigned int scaled = 0;
		for (auto const& region : *regions) {
			auto clip = dynamic_pointer_cast<AudioRegion> (region);
			check (clip && !clip->envelope_active () && !clip->has_region_fx (), "Unexpected region processing");
			scaled += clip->scale_amplitude () != 1.f;
		}
		report ("scaled", scaled);
		output (out_fd, collect (*track, {}, Freeze::Request {{}, 0, 118706, 0, 256}, nullptr, false));
		return;
	}
	// The fx-* checks reopen the actual saved inserts. Never add a
	// replacement when a stored plugin or the live suffix is missing.
	Inserts inserts;
	for (auto const* uri : {"urn:ardour:a-exp#stereo", "urn:ardour:a-reverb", "urn:ardour:a-eq"}) {
		if (baked && string (uri) != "urn:ardour:a-eq") {
			continue;
		}
		if (opened) {
			auto insert = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (inserts.size ()));
			check (insert && insert->plugin () && insert->plugin ()->unique_id () == uri, "Unexpected stored ACE");
			inserts.push_back (insert);
		} else {
			inserts.push_back (add (session, *track, PluginManager::instance ().lv2_plugin_info (), uri));
		}
	}
	check (!track->nth_plugin (inserts.size ()) && !track->nth_send (0) && count <= inserts.size (), "Unexpected send or plugin");
	auto gain = inserts.back ()->automation_control (Evoral::Parameter (PluginAutomation, 0, 1));
	check (bool (gain), "Missing EQ gain");
	if (!opened) {
		gain->set_value (8., PBD::Controllable::NoGroup);
	}
	if (mode == "fx-save") {
		validate_route (inserts);
		// Avoid rounding the tail cutoff to musical ticks in the saved range.
		session.config.set_default_time_domain (Temporal::AudioTime);
		session.set_session_extents (timepos_t (0), timepos_t (118706 + tail));
		session.butler ()->wait_until_finished ();
		check (!session.save_state (""), "Failed to save ACE session");
		return;
	}
	if (opened) {
		check (session.current_end_sample () == 118706 + tail, "Saved range lost the tail cutoff");
		check (gain->get_value () == 8. && gain->automation_state () == Off, "Changed EQ");
		report ("inserts", inserts.size ());
	}
	Freeze::Request req {{}, 0, 118706, tail, 256};
	for (unsigned int i = 0; i < count; ++i) {
		req.prefix.push_back (inserts[i]->id ());
	}
	Freeze cache (*track);
	if (mode == "fx-send" || mode == "fx-sidechain") {
		if (mode == "fx-sidechain") {
			check (track->add_remove_sidechain (inserts[0], true) && inserts[0]->has_sidechain () &&
			       inserts[0]->sidechain_input_ports ().n_audio (), "Cannot add test sidechain");
		} else {
			auto send = make_shared<Send> (session, track->pannable (), track->mute_master ());
			{
				PBD::Mutex::Lock lock (session.engine ().process_lock ());
				send->output ()->ensure_io (inserts[1]->input_streams (), false);
			}
			check (!track->add_processor (send, inserts[1]) && track->nth_send (0) == send, "Cannot insert test send");
		}
		auto refused = cache.render (req, Action::Freeze);
		check (refused.status == Status::Refused && !refused.audio && !refused.dsp_calls, "Unsafe routing accepted");
		report ("refused", refused.reason);
		return;
	}
	if (mode == "fx-detector" || mode == "sidechain" || mode == "pins") {
		negative (cache, req, *inserts.front (), mode == "fx-detector" ? "sidechain" : mode);
		return;
	}
	validate_route (inserts, !baked);
	if (mode == "fx-playlist" || mode == "fx-split-playlist" || mode == "fx-dry") {
		req.prefix.clear ();
		output (out_fd, collect (*track, {}, req, nullptr, false));
		return;
	}
	if (mode == "inspect") {
		report ("routing", "stereo-identity");
		report ("latency", 0);
		report ("sidechain", "off");
		return;
	}
	if (mode == "incremental" || mode == "discard") {
		D5::Report stats;
		Loan loan (session);
		auto pcm = D5::experiment (*track, inserts, req, edit, stats);
		for (auto const& field : stats) {
			report (field.first, field.second);
		}
		output (out_fd, pcm);
		return;
	}
	if (mode == "native-edit") {
		D5::apply_edit (*track, edit);
	}
	if (mode == "native" || mode == "native-edit" || mode == "fx-reference" || mode == "fx-baked" || mode == "fx-split") {
		output (out_fd, collect (*track, inserts, req, nullptr, false));
		return;
	}
	check (mode == "prefix" || mode == "chain" || mode == "fx-freeze", "Unknown operation");
	auto cold = cache.render (req, Action::Freeze, [cancel_after] (uint64_t calls) {
		return cancel_after >= 0 && calls >= uint64_t (cancel_after);
	});
	report ("freeze_calls", cold.dsp_calls);
	if (cancel_after >= 0) {
		check (cold.status == Status::Cancelled && !cold.audio &&
		       cache.render (req, Action::ReadFrozen).status == Status::Empty, "Cancellation was not confirmed");
		report ("status", "cancelled");
		return;
	}
	check (cold.status == Status::Frozen && cold.audio && cold.dsp_calls, "Freeze failed: " + cold.reason);
	auto hit = cache.render (req, Action::ReadFrozen);
	check (hit.status == Status::Hit && hit.audio == cold.audio && hit.key == cold.key && !hit.dsp_calls,
	       "Unverified cache hit");
	report ("key", hit.key);
	report ("hit_calls", hit.dsp_calls);
	output (out_fd, collect (*track, inserts, req, hit.audio.get (), mode == "chain"));

	// Exercise invalidation on this disposable copy only. Never save or import.
	if (mode == "fx-freeze") {
		auto blend = inserts[1]->automation_control (Evoral::Parameter (PluginAutomation, 0, 4));
		check (blend && blend->automation_state () == Off && blend->get_value () != .75, "Missing Reverb blend");
		blend->set_value (.75, PBD::Controllable::NoGroup);
	} else {
		auto clip = dynamic_pointer_cast<AudioRegion> (regions->front ());
		check (bool (clip), "Missing first clip");
		clip->set_scale_amplitude (clip->scale_amplitude () * .5f);
	}
	auto stale = cache.render (req, Action::ReadFrozen);
	check (stale.status == Status::Stale && !stale.audio && !stale.dsp_calls && stale.key != hit.key &&
	       cache.render (req, Action::ReadFrozen).status == Status::Empty, "Failed to invalidate");
	report ("stale_key", stale.key);
	report ("invalidation", "Stale->Empty");
	report ("status", "verified");
}
} // namespace

int
main (int argc, char** argv)
{
	try {
		auto const* home = getenv ("HOME");
		check (argc >= 6 && home && string (home) == Glib::get_current_dir () &&
		       string (home).find ("/tmp/d5-freeze-") == 0 && access (".private-worker", F_OK) == 0, "Use freeze.py");
		string const mode = argv[1];
		unsigned int const count = stoul (argv[2]);
		unsigned int const tail = stoul (argv[3]);
		check (count && count <= 3 && tail <= 48000, "Invalid request");
		D5::Edit edit {0, {}, mode == "discard"};
		if (mode == "incremental" || mode == "discard" || mode == "native-edit") {
			check (argc >= 8 && argc <= 507, "Missing checkpoint or region numbers");
			edit.checkpoint_blocks = stoul (argv[6]);
			for (int i = 7; i < argc; ++i) {
				edit.regions.push_back (stoul (argv[i]));
			}
		} else {
			check (argc == 6, "Unexpected edit");
		}
		auto root = Glib::path_get_dirname (home);
		auto modules = root + "/bundled";
		check (getenv ("ARDOUR_DLL_PATH") && modules == getenv ("ARDOUR_DLL_PATH"), "Private bundles required");
		auto outside = root + "/outside";
		check (access (outside.c_str (), F_OK) == 0, "Missing isolation probe");
		isolate (home, modules);
		check (open (outside.c_str (), O_RDONLY) == -1 && errno == EACCES, "Isolation probe failed");
		check (ARDOUR::init (true, ""), "Ardour initialization failed");
		Temporal::reset ();
		{
			TestUI ui;
			auto engine = AudioEngine::instance ();
			check (engine && engine->set_backend ("None (Dummy)", "Offline prefix", ""), "Dummy required");
			check (!engine->set_sample_rate (48000) && !engine->set_buffer_size (1024) && !engine->start (), "Dummy setup failed");
			auto const dir = string (home) + "/Fixture";
			if (mode == "seed" || mode == "seed-gain") {
				BusProfile profile;
				profile.master_out_channels = 2;
				Session session (*engine, dir, "Fixture", &profile);
				create_dry (session, mode == "seed-gain");
			} else {
				Session session (*engine, dir, "Fixture");
				run_copy (session, mode, count, tail, stol (argv[4]), stoi (argv[5]), edit);
				session.butler ()->wait_until_finished ();
			}
			engine->stop ();
		}
		ARDOUR::cleanup ();
	} catch (exception const& error) {
		cerr << "D5 refused: " << error.what () << endl;
		return 1;
	} catch (...) {
		cerr << "D5 refused: worker error" << endl;
		return 1;
	}
	return 0;
}
