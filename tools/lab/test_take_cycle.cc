/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <array>
#include <atomic>
#include <cstdlib>
#include <fstream>
#include <glibmm/miscutils.h>
#include <iostream>
#include <map>
#include <set>
#include <vector>

#include "pbd/memento_command.h"

#include "ardour/ardour.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_port.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audiofilesource.h"
#include "ardour/audioregion.h"
#include "ardour/automation_control.h"
#include "ardour/internal_send.h"
#include "ardour/io.h"
#include "ardour/location.h"
#include "ardour/playlist.h"
#include "ardour/playlist_factory.h"
#include "ardour/rc_configuration.h"
#include "ardour/session.h"
#include "ardour/session_playlists.h"
#include "pbd/stateful_diff_command.h"
#include "test_ui.h"

using namespace ARDOUR;
using namespace Temporal;
using namespace std;

static constexpr samplepos_t first = 2048, frames = 8192;
static constexpr int         block = 256;
static void
check (bool ok, const string& msg)
{
	if (!ok) {
		/* A failure can leave disk callbacks in flight. Stop this isolated
		 * test process before unwinding objects captured by those callbacks. */
		cerr << "FAIL " << msg << endl;
		std::_Exit (1);
	}
}

template <class F>
void
wait_for (const char* msg, F ready)
{
	auto limit = g_get_monotonic_time () + 8000000;
	while (!ready ()) {
		check (g_get_monotonic_time () < limit, msg);
		g_usleep (1000);
	}
}

/* The period divides both the Dummy block and the internal latency
 * compensation. The low bits identify each take/channel pair exactly. */
static Sample
pcm (int take, int channel, int sample)
{
	return ((sample * 5 % 16 - 8) * 4096 + take * 2 + channel + 1) / 65536.f;
}

using Lists = array<shared_ptr<Playlist>, 3>;
using Voice = shared_ptr<AudioTrack>;
struct Take {
	string whole, left, right;
};
using Log = vector<Take>;

static int
cut (int k)
{ return 3301 + 137 * k; }

static void
verify_pcm (const shared_ptr<AudioSource>& src, int i, int c)
{
	check (src && src->length ().samples () == frames, "source length, take " + to_string (i));
	vector<Sample> data (frames);
	check (src->read (data.data (), 0, frames) == frames, "short source");
	for (int f = 0; f < frames; ++f) {
		if (data[f] != pcm (i, c, f)) {
			check (false, "PCM take " + to_string (i) + " channel " + to_string (c) + " frame " + to_string (f));
		}
	}
}

/* Recompute the multiset from the punch and split script. Only persistent
 * identities come from the capture manifest, never the saved playlist XML. */
static void
verify (const Lists& pls, const Log& log, bool split)
{
	const int        count = log.size ();
	map<string, int> by_source;
	for (int i = 0; i < count; ++i) {
		check (by_source.emplace (log[i].left, i).second, "reused left channel");
	}
	for (int k = 0; k < 3; ++k) {
		auto                        pl  = pls[k];
		int                         top = count - 3 + k;
		set<pair<int, samplepos_t>> expected;
		for (int i = k; i < count; i += 3)
			expected.emplace (i, 0);
		if (split)
			expected.emplace (top, cut (k));
		auto regions = pl->region_list ();
		for (auto& base : *regions) {
			auto r = dynamic_pointer_cast<AudioRegion> (base);
			check (r && r->n_channels () == 2 && !r->muted () && r->opaque (), "unexpected region");
			auto found = by_source.find (r->source ()->id ().to_s ());
			check (found != by_source.end (), "unexpected source");
			int    i      = found->second;
			auto   offset = r->start ().samples ();
			string where  = "playlist " + to_string (k) + " take " + to_string (i);
			check (expected.erase ({ i, offset }) == 1, "duplicate, displaced or unexpected " + where);
			bool part = split && i == top;
			auto end  = part && offset == 0 ? cut (k) : frames;
			check (part || r->id ().to_s () == log[i].whole, "changed region ID " + where);
			check (r->first_sample () == first + offset && r->length_samples () == end - offset, "bounds " + where);
			check (r->source (1)->id ().to_s () == log[i].right, "wrong channel " + where);
			if (!offset) {
				for (int c = 0; c < 2; ++c)
					verify_pcm (r->audio_source (c), i, c);
			}
		}
		check (expected.empty (), "missing regions in playlist " + to_string (k));
		for (auto f : { 0, cut (k) - 1, cut (k), int (frames - 1) }) {
			auto r = pl->top_region_at (timepos_t (first + f));
			check (r && r->source ()->id ().to_s () == log[top].left, "wrong top layer");
		}
	}
}

static void
history (Session& s, const Voice& tr, const Lists& pls, const Log& log)
{
	const uint32_t count = log.size ();
	check (s.undo_depth () == count + 4 && !s.redo_depth (), "history depth");
	check (tr->playlist () == pls[0], "saved playlist");
	verify (pls, log, true);
	s.undo (1);
	check (tr->playlist () == pls[2], "undo switch");
	s.undo (3);
	verify (pls, log, false);
	s.undo (count);
	check (!s.undo_depth () && s.redo_depth () == count + 4, "undo depth");
	for (auto& pl : pls)
		check (!pl->n_regions (), "undo captures");
	s.redo (count);
	verify (pls, log, false);
	s.redo (4);
	check (tr->playlist () == pls[0] && !s.redo_depth (), "redo switch");
	verify (pls, log, true);
}

static void
record (Session& s, AudioEngine& engine, int count)
{
	s.config.set_default_time_domain (AudioTime);
	s.config.set_use_region_fades (false);
	s.config.set_use_transport_fades (false);
	s.config.set_use_monitor_fades (false);
	s.config.set_native_file_data_format (FormatFloat);
	s.config.set_native_file_header_format (WAVE);
	s.config.set_auto_return (false);
	check (s.sample_rate () == 48000 && s.get_block_size () == block, "wrong sample rate or buffer");
	s.set_session_extents (timepos_t (0), timepos_t (16384));
	s.set_session_range_is_free (false);
	auto loc = new Location (s, timepos_t (first), timepos_t (first + frames), "Punch", Location::IsAutoPunch);
	s.locations ()->add (loc, true);
	s.set_auto_punch_location (loc);
	auto tracks = s.new_audio_track (2, 2, nullptr, 1, "Voice", PresentationInfo::max_order);
	check (tracks.size () == 1, "new track");
	auto  tr = tracks.front ();
	Log   log;
	Lists pls{ tr->playlist () };
	for (int k = 1; k < 3; ++k) {
		pls[k] = PlaylistFactory::create (DataType::AUDIO, s, "Voice-" + to_string (k));
		check (bool (pls[k]), "create playlist");
	}
	array<shared_ptr<AudioPort>, 2> ports;
	atomic<int>                     index{ 0 };
	PBD::ScopedConnection           feed;
	{
		PBD::Mutex::Lock lock (engine.process_lock ());
		tr->input ()->disconnect ();
		for (int c = 0; c < 2; ++c) {
			auto p   = engine.register_output_port (DataType::AUDIO, "cycle" + to_string (c));
			ports[c] = dynamic_pointer_cast<AudioPort> (p);
			check (ports[c] && !tr->input ()->connect (tr->input ()->nth (c), p->name ()), "feed connect");
		}
		/* Feed the two internal output ports before Dummy gathers the
		 * track inputs. No files, devices or allocation in this callback. */
		InternalSend::CycleStart.connect_same_thread (feed, [&] (pframes_t n) {
			int i = index.load ();
			for (int c = 0; c < 2; ++c) {
				auto out = ports[c]->get_audio_buffer (n).data ();
				for (pframes_t f = 0; f < n; ++f)
					out[f] = pcm (i, c, f);
			}
		});
	}
	s.set_all_tracks_record_enabled (true);
	wait_for ("arm", [&] { return tr->rec_enable_control ()->get_value () > 0; });
	g_usleep (200000);
	for (int i = 0; i < count; ++i) {
		auto pl = pls[i % 3];
		if (i) {
			check (!tr->use_playlist (DataType::AUDIO, pl), "playlist");
		}
		check (pl && tr->playlist () == pl, "wrong active playlist");
		index = i;
		s.request_locate (0, true);
		wait_for ("locate", [&] { return s.transport_sample () == 0 && s.transport_stopped () && !s.transport_locating (); });
		s.config.set_punch_in (true);
		s.config.set_punch_out (true);
		atomic<bool>          done{ false };
		PBD::ScopedConnection capture;
		s.RecordPassCompleted.connect_same_thread (capture, [&] { done = true; });
		auto src   = tr->write_source ();
		auto right = tr->write_source (1);
		check (src && right && src != right, "missing stereo input");
		s.maybe_enable_record (false);
		s.request_roll ();
		wait_for ("roll", [&] { return s.transport_sample () >= first + frames + 1024; });
		s.request_stop ();
		wait_for ("stop", [&] { return done && s.transport_stopped () && !s.transport_locating (); });
		auto r = pl->top_region_at (timepos_t (first));
		check (r && r->source () == src && r->source (1) == right &&
		           r->first_sample () == first && r->length_samples () == frames,
		       "capture " + to_string (i));
		log.push_back ({ r->id ().to_s (), src->id ().to_s (), r->source (1)->id ().to_s () });
		check (pl->n_regions () == unsigned (1 + i / 3), "capture count");
	}
	s.set_all_tracks_record_enabled (false);
	wait_for ("disarm", [&] { return !tr->rec_enable_control ()->get_value (); });
	{
		PBD::Mutex::Lock lock (engine.process_lock ());
		feed.disconnect ();
		tr->input ()->disconnect ();
		for (auto& p : ports)
			engine.unregister_port (p);
	}
	verify (pls, log, false);
	for (int k = 0; k < 3; ++k) {
		auto pl = pls[k];
		check (!tr->use_playlist (DataType::AUDIO, pl), "select for split");
		auto top = pl->top_region_at (timepos_t (first));
		check (top && top->id ().to_s () == log[count - 3 + k].whole, "split target");
		s.begin_reversible_command ("Split");
		pl->freeze ();
		pl->clear_changes ();
		pl->split_region (top, timepos_t (first + cut (k)));
		s.add_command (new PBD::StatefulDiffCommand (pl));
		pl->thaw ();
		s.commit_reversible_command ();
	}
	/* Match the editor's undoable playlist selector. */
	auto before = &tr->playlist_state ();
	check (!tr->use_playlist (DataType::AUDIO, pls[0]), "final switch");
	s.begin_reversible_command ("Switch");
	s.commit_reversible_command (new MementoCommand<Track> (*tr, before, &tr->playlist_state ()));
	history (s, tr, pls, log);
	check (!s.save_state (""), "save");
	ofstream out ("manifest");
	for (auto& pl : pls)
		out << pl->id ().to_s () << endl;
	for (auto& t : log)
		out << t.whole << ' ' << t.left << ' ' << t.right << endl;
	check (out.good (), "manifest");
}

static void
reopen (Session& s, int count)
{
	ifstream in ("manifest");
	check (s.sample_rate () == 48000 && s.current_end_sample () == 16384, "reopened session range");
	auto tr = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (bool (tr), "missing track");
	Lists pls;
	for (auto& pl : pls) {
		string id;
		in >> id;
		pl = s.playlists ()->by_id (PBD::ID (id));
		check (bool (pl), "missing playlist " + id);
	}
	Log log (count);
	for (auto& t : log)
		in >> t.whole >> t.left >> t.right;
	check (in.good (), "manifest");
	check (!s.restore_history (""), "restore history");
	history (s, tr, pls, log);
}

int
main (int argc, char** argv)
{
	check (argc == 3 && ifstream (".cycle-sandbox").good (), "use test_take_cycle.py");
	const string action = argv[1];
	const int    count  = stoi (argv[2]);
	check ((action == "record" || action == "reopen") && (count == 6 || count == 120), "bad test mode");
	check (ARDOUR::init (true, ""), "init");
	Temporal::reset ();
	{
		TestUI ui;
		auto   engine = AudioEngine::instance ();
		check (engine && engine->set_backend ("None (Dummy)", "Cycle", ""), "Dummy");
		check (!engine->set_sample_rate (48000) && !engine->set_buffer_size (block) && !engine->start (), "engine");
		Config->set_save_history (true);
		Config->set_history_depth (512);
		Config->set_saved_history_depth (512);
		string dir = Glib::build_filename (Glib::get_current_dir (), "Cycle");
		if (action == "record") {
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, dir, "Cycle", &profile);
			record (session, *engine, count);
		} else {
			Session session (*engine, dir, "Cycle");
			reopen (session, count);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	cout << "PASS " << action << " " << count << " stereo takes, " << count + 4 << " Undo/Redo" << endl;
}
