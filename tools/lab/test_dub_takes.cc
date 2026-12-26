/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <atomic>
#include <cstdlib>
#include <iostream>
#include <random>
#include <thread>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/automation_control.h"
#include "ardour/playlist_factory.h"
#include "ardour/region_factory.h"
#include "ardour/session.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "pbd/stateful_diff_command.h"
#include "dub_canvas_playlist.h"
#include "test_ui.h"

#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
using namespace Temporal;
using namespace Dubbing;

static void
test_index ()
{
	using R = TakeIndex::Range;
	const TakeIndex edge ({{0, 100}, {100, 101}, {101, 111}, {100, 100}, {105, 50}});
	assert (edge.count (100, 101) == 1 && edge.count (99, 102) == 3);
	assert (!edge.count (111, 121) && !edge.count (0, 0) && !edge.count (101, 100));

	std::mt19937 rng (42);
	auto point = [&] { return int (rng () % 150) - 25; };
	for (int trial = 0; trial < 100; ++trial) {
		std::vector<R> regions;
		for (int i = 0; i < trial; ++i) {
			regions.push_back ({point (), point ()});
		}
		TakeIndex index (regions);
		for (int i = 0; i < 100; ++i) {
			const int64_t a = point (), b = point ();
			size_t expected = 0;
			for (auto r : regions) {
				expected += std::max (r.first, a) < std::min (r.second, b);
			}
			assert (index.count (a, b) == expected);
		}
	}
	TakeIndex stacked (std::vector<R> (10000, {0, 20000}));
	for (int i = 0; i < 10000; ++i) {
		assert (stacked.count (i, i + 10000) == 10000);
	}
}

/* Dispatch queued PBD slots from the disk thread like Gtkmm2ext::UI. */
class TakeUI : public TestUI
{
public:
	void do_request (TestUIRequest* req) override
	{
		if (req->type == CallSlot) {
			req->the_slot ();
		}
	}

	void drain ()
	{
		handle_ui_requests ();
		auto context = Glib::MainContext::get_default ();
		while (context->iteration (false)) {}
	}

	template <typename Predicate>
	void wait (const char* description, Predicate ready)
	{
		const gint64 deadline = g_get_monotonic_time () + 8000000;
		while (!ready ()) {
			if (g_get_monotonic_time () >= deadline) {
				std::cerr << "Timed out: " << description << std::endl;
				std::abort ();
			}
			drain ();
			g_usleep (1000);
		}
	}
};

static void
exercise (TakeUI& ui, Session& session, const std::string& dir)
{
	auto tracks = session.new_audio_track (1, 2, nullptr, 1, "Voice", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	auto track = tracks.front ();
	auto original = track->playlist ();
	auto other = PlaylistFactory::create (DataType::AUDIO, session, "Other");
	auto source = SourceFactory::createWritable (DataType::AUDIO, session, dir + "/voice.wav", session.sample_rate ());
	auto file = std::dynamic_pointer_cast<SndFileSource> (source);
	std::vector<Sample> samples (48000, 0.25f);
	assert (file && file->write (samples.data (), samples.size ()) == 48000);
	auto add = [&] (samplepos_t start) {
		PBD::PropertyList props;
		props.add (Properties::name, std::string ("Line"));
		props.add (Properties::start, timepos_t (500));
		props.add (Properties::length, timecnt_t (12000));
		auto region = RegionFactory::create (source, props);
		original->add_region (region, timepos_t (start));
		return region;
	};
	auto a = add (2000);
	auto b = add (8000);
	b->set_muted (true);
	const auto thread = std::this_thread::get_id ();
	size_t calls = 0, count = 0;
	auto display = [&] (const TakeIndex& index) {
		assert (thread == std::this_thread::get_id ());
		++calls;
		count = index.count (0, 10000);
	};
	auto watch = std::make_unique<TakeWatch> (track, &ui, display);
	ui.drain ();
	assert (calls == 1 && count == 2);

	session.begin_reversible_command ("Move");
	b->clear_changes ();
	b->set_position (timepos_t (10000));
	session.add_command (new PBD::StatefulDiffCommand (b));
	session.commit_reversible_command ();
	ui.drain ();
	assert (count == 1);
	session.undo (1);
	ui.drain ();
	assert (count == 2);
	session.redo (1);
	ui.drain ();
	assert (count == 1);

	auto before = calls;
	a->trim_front (timepos_t (10500));
	a->set_position (timepos_t (12000));
	b->set_position (timepos_t (13000));
	assert (calls == before);
	ui.drain ();
	assert (count == 0 && calls == before + 1);
	auto c = add (1000);
	ui.drain ();
	assert (count == 1);
	original->split_region (c, timepos_t (5000));
	ui.drain ();
	assert (count == 2);

	assert (!track->use_playlist (DataType::AUDIO, other));
	ui.drain ();
	assert (count == 0);
	before = calls;
	original->remove_region (a);
	ui.drain ();
	assert (calls == before);

	/* No manual refresh. A real Dummy capture must notify the new playlist. */
	session.set_all_tracks_record_enabled (true);
	ui.wait ("arm", [&] { return track->rec_enable_control ()->get_value () > 0; });
	/* Allow the engine to finish arming, as in perf/stop_probe.cc. */
	g_usleep (200000);
	session.maybe_enable_record (false);
	session.request_roll ();
	ui.wait ("record", [&] { return session.actively_recording () && session.transport_sample () >= 4096; });
	/* Keep the GUI idle until the disk thread has queued the new region.
	 * Closing another lane at that point must invalidate its pending slot. */
	size_t extra = 0;
	auto closing = std::make_unique<TakeWatch> (track, &ui, [&] (const TakeIndex&) { ++extra; });
	ui.drain ();
	assert (extra == 1);
	std::atomic<bool> complete {false};
	PBD::ScopedConnection pass;
	session.RecordPassCompleted.connect_same_thread (pass, [&] { complete = true; });
	session.request_stop ();
	const auto deadline = g_get_monotonic_time () + 8000000;
	while (!complete) {
		assert (g_get_monotonic_time () < deadline);
		g_usleep (1000);
	}
	closing.reset ();
	ui.wait ("stop and see take", [&] { return count == 1 && session.transport_stopped (); });
	assert (extra == 1);
	assert (other->n_regions () == 1);
	session.set_all_tracks_record_enabled (false);
	ui.wait ("disarm", [&] { return track->rec_enable_control ()->get_value () == 0; });

	session.undo (1);
	ui.drain ();
	assert (count == 0 && other->n_regions () == 0);
	session.redo (1);
	ui.drain ();
	assert (count == 1 && other->n_regions () == 1);

	assert (!track->use_playlist (DataType::AUDIO, original));
	ui.drain ();
	assert (count == 2);
	before = calls;
	watch->queue ();
	watch.reset ();
	ui.drain ();
	assert (calls == before);
}

int main (int argc, char** argv)
{
	test_index ();
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TakeUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Takes test", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, std::string (argv[1]) + "/Takes", "Takes", &profile);
			exercise (ui, session, argv[1]);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  take counts, edit burst, Undo/Redo, playlist switch, Dummy capture, teardown\n";
}
