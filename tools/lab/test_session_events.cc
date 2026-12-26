/* SPDX-License-Identifier: GPL-3.0-or-later
 * Exercise SessionEvent ownership against libardour and the Dummy backend.
 */
#include <atomic>
#include <chrono>
#include <iostream>
#include <thread>
#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/session.h"
#include "test_ui.h"

#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
using namespace std::chrono_literals;

using Event = SessionEvent;
using Token = std::weak_ptr<int>;

/* Check the event's destructor without dereferencing any released storage. */
static Event*
tracked (Token& token, Event::Type type, samplepos_t when, Event::Action action = Event::Add)
{
	auto ev = new Event (type, action, when, 0, 0.);
	auto ref = std::make_shared<int> (1);
	token = ref;
	ev->rt_slot = [ref] { assert (false); };
	ev->rt_return = [] (Event*) { assert (false); };
	return ev;
}

struct ReturnLoop final : PBD::EventLoop {
	ReturnLoop () : EventLoop ("return") {}
	bool call_slot (InvalidationRecord*, const std::function<void ()>& f) override
	{
		if (reject) {
			return false;
		}
		assert (!pending);
		pending = f;
		return true;
	}
	PBD::RWLock& slot_invalidation_rwlock () override { return lock; }
	PBD::RWLock lock;
	bool reject = false;
	std::function<void ()> pending;
};

struct EventSession final : Session {
	using Session::Session;
	using SessionEventManager::process_event;

	void drain ()
	{
		auto deadline = std::chrono::steady_clock::now () + 5s;
		for (;;) {
			{
				PBD::Mutex::Lock lock (engine ().process_lock ());
				if (pending_events.read_space () == 0 && immediate_events.empty () && transport_stopped ()) {
					return;
				}
			}
			assert (std::chrono::steady_clock::now () < deadline);
			std::this_thread::sleep_for (2ms);
		}
	}

	void exercise_deferral ()
	{
		drain ();
		Token marker, punch, removed, superseded, updated;
		{
			/* A buffer adjustment sets a real post-transport work flag.
			 * Keep the process callback out until both events are deferred. */
			PBD::Mutex::Lock lock (engine ().process_lock ());
			auto a = tracked (marker, Event::TransportStateChange, 48000);
			auto b = tracked (punch, Event::PunchIn, 96000);
			merge_event (a);
			merge_event (b);
			merge_event (new Event (Event::AdjustPlaybackBuffering, Event::Add, Event::Immediate, 0, 0.));
			/* The adjustment itself can be deferred by startup work. */
			auto const prior = immediate_events.size ();
			process_event (a);
			assert (!marker.expired ());
			process_event (b);
			assert (!punch.expired ());
			auto c = tracked (removed, Event::Skip, 144000);
			merge_event (c);
			process_event (c);
			merge_event (new Event (Event::Skip, Event::Remove, 144000, 0, 0.));
			assert (removed.expired ());
			auto d = tracked (superseded, Event::PunchOut, 192000, Event::Replace);
			merge_event (d);
			process_event (d);
			merge_event (tracked (updated, Event::PunchOut, 240000, Event::Replace));
			assert (superseded.expired () && !updated.expired ());
			assert (immediate_events.size () == prior + 2);
			auto i = immediate_events.rbegin ();
			assert (*i == b && *++i == a);
		}
		drain ();
		PBD::Mutex::Lock lock (engine ().process_lock ());
		assert (marker.expired () && !punch.expired ());
		_clear_event_type (Event::PunchIn);
		_clear_event_type (Event::PunchOut);
		assert (punch.expired () && updated.expired ());
	}

	void exercise_callbacks (ReturnLoop& loop, Token& returned, std::atomic<int>& completed)
	{
		/* Do this before engine_halted requests post-transport work.
		 * Exclude the process callback while dispatching on the test UI. */
		PBD::Mutex::Lock lock (engine ().process_lock ());
		assert (pending_events.read_space () == 0);
		Token cleared;
		{
			auto ref = std::make_shared<int> (1);
			cleared = ref;
			clear_events (Event::Skip, [ref, &completed] { ++completed; });
		}
		Event* ev = nullptr;
		assert (pending_events.read (&ev, 1) == 1 && ev->action == Event::Clear);
		merge_event (ev); // dispatch back to the calling TestUI
		assert (cleared.expired () && completed == 1);

		/* A completed RT operation belongs exclusively to its return loop.
		 * Keep the callback until after the session is gone. */
		ev = new Event (Event::RealTimeOperation, Event::Add, 48000, 0, 0.);
		ev->rt_slot = [&completed] { ++completed; };
		auto ref = std::make_shared<int> (2);
		returned = ref;
		ev->rt_return = [ref, &completed] (Event* e) { ++completed; delete e; };
		ref.reset ();
		ev->event_loop = &loop;
		merge_event (ev);
		process_event (ev);
		assert (completed == 2 && loop.pending && !returned.expired ());

		/* Refusal to queue a return must also release the event. */
		loop.reject = true;
		Token refused;
		ev = new Event (Event::Skip, Event::Clear, Event::Immediate, 0, 0.);
		auto hold = std::make_shared<int> (3);
		refused = hold;
		ev->rt_return = [hold] (Event*) { assert (false); };
		hold.reset ();
		ev->event_loop = &loop;
		merge_event (ev);
		assert (refused.expired ());
	}

	/* No process callback can consume the queues after engine->stop (). */
	void stage_shutdown (Token& scheduled, Token& immediate, Token& pending)
	{
		merge_event (tracked (scheduled, Event::TransportStateChange, 96000));
		merge_event (tracked (immediate, Event::RealTimeOperation, Event::Immediate));
		Token closed;
		set_deletion_in_progress ();
		queue_event (tracked (closed, Event::Audition, Event::Immediate));
		clear_deletion_in_progress ();
		assert (closed.expired ());

		/* A departed producer leaves its pool with the butler. Fill the
		 * real ring, then verify both failed admission and cancellation. */
		std::thread producer ([&] {
			Event::create_per_thread_pool ("event producer", 4096);
			auto owner = std::make_shared<int> (4);
			pending = owner;
			auto space = pending_events.write_space ();
			assert (space > 0 && space < Event::pool_available ());
			for (size_t n = 0; n < space; ++n) {
				auto queued = new Event (Event::Skip, Event::Clear, Event::Immediate, 0, 0.);
				queued->rt_slot = [owner] { assert (false); };
				queue_event (queued);
			}
			assert (pending_events.write_space () == 0);
			Token overflow;
			queue_event (tracked (overflow, Event::RealTimeOperation, Event::Immediate));
			assert (overflow.expired ());
		});
		producer.join ();
		assert (!scheduled.expired () && !immediate.expired () && !pending.expired ());
	}
};

int main (int argc, char** argv)
{
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		ReturnLoop loop;
		Token returned, scheduled, immediate, pending;
		std::atomic<int> completed { 0 };
		auto ev = new Event (Event::Skip, Event::Clear, Event::Immediate, 0, 0.);
		auto pool = ev->event_pool ();
		delete ev;
		assert (pool->empty ());
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Event test", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			EventSession session (*engine, std::string (argv[1]) + "/Events", "Events", &profile);
			session.exercise_deferral ();
			session.exercise_callbacks (loop, returned, completed);
			assert (!engine->stop ());
			session.stage_shutdown (scheduled, immediate, pending);
		}
		assert (scheduled.expired () && immediate.expired () && pending.expired ());
		assert (completed == 2 && !returned.expired ());
		loop.pending ();
		loop.pending = {};
		assert (completed == 3 && returned.expired () && pool->empty ());
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  session event deferral, cancellation, pool ownership and callback returns\n";
}
