// SPDX-License-Identifier: GPL-3.0-or-later
// Included only in the independently built edge probe. No engine state is
// changed through non-public access. All commands go through Session.
static_assert (atomic<bool>::is_always_lock_free && atomic<int>::is_always_lock_free &&
               atomic<unsigned>::is_always_lock_free, "Feedback requires lock-free atomics");
const char* const generator = "Sine Sweep";
constexpr samplepos_t cue = 3821, punch_in = 12013, punch_out = 24516;
constexpr samplecnt_t duration = punch_out - punch_in;

// Read only in SendFeedback or with the process lock while stopped. An idle
// Butler does not mean RT has consumed its completion or old EndRoll events.
bool quiet (Session& s)
{
	return s.transport_stopped () && !s.butler ()->transport_work_requested () &&
	       !s.non_realtime_work_pending () && s.immediate_events.empty () &&
	       !s.pending_events.read_space () && !s.butler ()->playlist_scan_pending ();
}

[[maybe_unused]] bool has_stop (Session& s)
{
	return any_of (s.immediate_events.begin (), s.immediate_events.end (),
	               [] (SessionEvent* e) { return e->type == SessionEvent::EndRoll; });
}

template<class Predicate>
void observe (const char* error, Predicate ready)
{
	auto const limit = g_get_monotonic_time () + 5000000;
	while (!ready ()) {
		check (g_get_monotonic_time () < limit, error);
		g_usleep (100);
	}
}

#ifdef RECORD_GUARD_TAIL
#include "record_guard_tail.h"
#else
// Recreate the pending/deferred ordering after startup on an otherwise idle
// session. An earlier EndRoll (from buffer adjustment) must be observable.
[[maybe_unused]] void order_control (Session& s, AudioTrack& track, bool stale)
{
	s.set_all_tracks_record_enabled (true);
	wait_until (s, "Initial queue not empty", [&] { return quiet (s) && track.rec_enable_control ()->get_value () > 0; });
	auto valid = make_shared<atomic<bool>> (false);
	auto broken = make_shared<atomic<bool>> (false);
	auto deferred = make_shared<atomic<bool>> (false);
	PBD::ScopedConnection feedback;
	Session::SendFeedback.connect_same_thread (feedback, [&s, &track, deferred, valid, broken] {
		if (has_stop (s)) {
			deferred->store (true);
		}
		if (!s.transport_state_rolling ()) {
			return;
		}
		// During playback buffer adjustment the Butler also holds the
		// process lock for seek(). Never inspect a concurrent stop/locate.
		auto work = s.post_transport_work ();
		if (work && work != Session::PostTransportAdjustPlaybackBuffering) {
			return;
		}
		auto const& w = *track._disk_writer;
		// DiskWriter::check_record_status combines rolling (4), armed (2) and can_record (1).
		if (w._last_possibly_recording == 7 && w._capture_start_sample == punch_in) {
			valid->store (true);
		}
		if (!work && w._last_possibly_recording == 7 && !w._capture_start_sample) {
			broken->store (true);
		}
	});
	s.maybe_enable_record (false);
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		s.request_locate (cue, true, MustStop);
		if (stale) {
			s.adjust_capture_buffering ();
		}
		s.adjust_playback_buffering ();
	}
	observe ("No postponed EndRoll", [&] { return deferred->load (); });
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		check (has_stop (s) && s.get_record_enabled (), "Missed armed deferred stop window");
		if (stale) {
			// A second EndRoll replaces its deferred predecessor, leaving
			// the adjustments behind StartRoll in dispatch order.
			s.request_stop (false, false);
		}
		s.request_roll ();
	}
	if (stale) {
		observe ("No invalidated start", [&] { return broken->load (); });
		s.request_stop ();
		wait_until (s, "Diagnostic stop timeout", [&] { return quiet (s); });
		check (valid->load () && snapshot (track).empty (), "Missing before/after evidence");
		cout << "CONTROL missing-start" << endl;
		return;
	}
	wait_until (s, "Stale stop did not cancel roll", [&] {
		return quiet (s) && !s.get_record_enabled () && s.transport_sample () == cue;
	});
	check (snapshot (track).empty (), "Unexpected region after cancelled StartRoll");
	cout << "CONTROL deferred-EndRoll cancelled-StartRoll " << cue << endl;
}

enum class Action { NextTake, OnPass, OnHistory, FinalStop, DirectLocate, AtPunchOut, OneBlockEarly };

struct EdgePass {
	atomic<int> pass {0}, save {0}, xruns {0};
	atomic<unsigned> work_at_pass {0};
	atomic<bool> stop {false}, stopped {false}, ready {false};
	atomic<unsigned> overlap {0};
	atomic<bool> held {false}, signaled {false};
	unsigned cycle = 0, first_out = 0, first_full = 0, first_stopped = 0, first_ready = 0;
	samplepos_t stop_at = 0;
	samplecnt_t copied = 0;
	bool discontinuity = false, missed = false;
	unsigned work_at_ready = 0;
	int startup_left = -1;
	samplepos_t writer_end = 0;
	float low = 0, high = -60, reduction = 0;
	array<array<Sample, duration>, 2> reference;
};

using Pair = array<shared_ptr<AudioFileSource>, 2>;

struct Take {
	Pair source;
	shared_ptr<EdgePass> pass;
};

Take capture (Session& s, AudioTrack& track, PluginInsert& ace, Action action, samplepos_t locate,
              function<void ()> launch = {}, samplecnt_t latency_change = 0)
{
	auto p = make_shared<EdgePass> ();
	auto const latency = track.input ()->connected_latency (false) + latency_change;
	auto const begin = punch_in + latency;
	auto const end = punch_out + latency;
	auto const target = action == Action::AtPunchOut ? punch_out :
	                    action == Action::OneBlockEarly ? end - s.get_block_size () : end;
	bool const next = action == Action::NextTake;
	bool const history = action == Action::OnHistory;
	bool const early = history || action == Action::OnPass;
	Pair source {track.write_source (0), track.write_source (1)};
	for (auto const& ch : source) {
		check (ch && !ch->length ().samples (), "Next write source unavailable");
	}
	array<shared_ptr<AudioPort>, 2> ports {track.input ()->audio (0), track.input ()->audio (1)};
	PBD::ScopedConnectionList signals;
	auto hold = [&s, p] {
		// In this isolated interleaving hold only the non-RT Butler callback
		// until the next seek is processed. No wait in SendFeedback.
		if (s.engine ().in_process_thread () || !p->stop || p->signaled || s.undo_depth () != 1) {
			return;
		}
		auto& work = s.butler ()->should_do_transport_work;
		if (work.load () == 1 && (s.post_transport_work () & Session::PostTransportStop)) {
			p->signaled = true;
			auto limit = g_get_monotonic_time () + 1000000;
			while (!p->overlap && g_get_monotonic_time () < limit) {
				g_usleep (100);
			}
			p->held = p->overlap && work.load () == 2;
		}
	};
	if (history) {
		s.history ().Changed.connect_same_thread (signals, hold);
	}
	s.RecordPassCompleted.connect_same_thread (signals, [&s, p, hold, action] {
		p->work_at_pass = s.post_transport_work ();
		++p->pass;
		if (action == Action::OnPass) {
			hold ();
		}
	});
	s.SaveSessionRequested.connect_same_thread (signals, [p] (const string&) { ++p->save; });
	s.maybe_enable_record (false);
	s.Xrun.connect_same_thread (signals, [p] (samplepos_t sample) {
		if (sample >= 0) {
			++p->xruns;
		}
	});
	Session::SendFeedback.connect_same_thread (signals, [&s, &track, p, begin, end, ports, target, next, early, history, locate, plug = ace.plugin ()] {
		if (p->ready) {
			return;
		}
		++p->cycle;
		auto const pos = s.transport_sample ();
		if (p->stop) {
			if (!s.transport_stopped_or_stopping () && pos > p->stop_at) {
				p->missed = true;
			}
			if (!p->first_stopped && s.transport_stopped ()) {
				p->first_stopped = p->cycle;
				p->stopped = true;
			}
			if (early && p->stopped && pos == locate && s.transport_locating ()) {
				p->overlap = s.post_transport_work ();
			}
			// Locate may overlap the following playlist refill. StartRoll
			// waits for the locate and the entire queue to drain.
			bool const can_locate = s.transport_stopped () && !(s.post_transport_work () & Session::PostTransportStop);
			bool const complete = history ? !!p->overlap : p->pass && p->save;
			if (complete && (next ? can_locate : quiet (s))) {
				p->work_at_ready = s.post_transport_work ();
				p->first_ready = p->cycle;
				p->ready = true;
			}
			return;
		}
		if (p->startup_left < 0 && s.transport_state_rolling ()) {
			p->startup_left = s.engine ()._init_countdown;
		}
		if (s.actively_recording ()) {
			auto t = plug->get_parameter (4);
			p->low = min (p->low, t);
			p->high = max (p->high, t);
			p->reduction = max (p->reduction, plug->get_parameter (6));
		}
		// At unity speed the cycle ends at pos. AudioPort::_data is the
		// whole resampled input, even if a punch split the route's block.
		auto const block = s.get_block_size ();
		auto const from = max<samplepos_t> (pos - block, begin);
		auto const to = min<samplepos_t> (pos, end);
		if (to > from) {
			if (from != begin + p->copied || Port::cycle_nframes () != block) {
				p->discontinuity = true;
			} else {
				for (size_t i = 0; i < ports.size (); ++i) {
					copy_n (ports[i]->_data + (from - (pos - block)), to - from, p->reference[i].data () + p->copied);
				}
				p->copied += to - from;
			}
		}
		if (pos >= punch_out && !s.actively_recording ()) {
			if (!p->first_out) {
				p->first_out = p->cycle;
			}
			if (pos >= end) {
				p->first_full = p->cycle;
			}
			if (pos >= target) {
				p->writer_end = track.current_capture_end ();
				p->stop_at = pos;
				p->stop = true;
			}
		}
	});
	if (launch) {
		launch ();
	} else {
		s.request_roll ();
	}
	observe ("Punch-out timeout", [&] { return p->stop || p->xruns; });
	check (!p->xruns, "Xrun");
	s.request_stop ();
	if (early) {
		observe ("Missing stopped/history or pass edge", [&] { return p->stopped && p->signaled; });
		s.request_locate (locate, true, MustStop);
	} else if (action == Action::DirectLocate) {
		s.request_locate (locate, true, MustStop);
	}
	observe ("Post-stop timeout", [&] { return p->ready || p->xruns; });
	if (next) {
		s.request_locate (locate, true, MustStop);
	}
	if (early) {
		cout << "OVERLAP " << p->overlap << endl;
		check (p->held && (p->overlap & Session::PostTransportStop) && (p->overlap & Session::PostTransportLocate),
		       "Did not overlap stop and seek");
	}
	check (!p->missed, "Controller missed requested stop cycle");
	check (!p->xruns && !s.capture_xruns (), "Stop xrun");
	signals.drop_connections ();
	if (history) {
		check (!p->pass && !p->save, "Expected both notifications lost after interrupted stop");
	} else {
		check (p->pass == 1 && p->save == 1, "Capture signal count");
		check ((p->work_at_pass & Session::PostTransportStop) != 0, "Pass did not precede RT stop completion");
	}
	check (!p->discontinuity && p->high > -12 && p->low < -38 && p->reduction > 1, "Input or ACE");
	return {source, p};
}

void verify_take (const Take& take, unsigned trial, bool short_stop, const Clips& clips)
{
	auto& p = *take.pass;
	auto const& source = take.source;
	auto const frames = source[0]->length ().samples ();
	cout << "EDGE " << trial << " stop " << p.stop_at << " copied " << p.copied << " frames " << frames
	     << " out " << p.first_out << " full " << p.first_full << " stopped " << p.first_stopped
	     << " ready " << p.first_ready << " work " << p.work_at_ready
	     << " pass " << p.pass << " save " << p.save << " passwork " << p.work_at_pass << " startup " << p.startup_left << " writer " << p.writer_end << endl;
	check (p.writer_end == punch_in + frames, "DiskWriter and WAV disagree");
	check (frames == p.copied && frames > 0 && (short_stop ? frames < duration : frames == duration), "Stop boundary");
	auto const& clip = clips.at (trial - 1);
	check (get<1> (clip) == punch_in && get<2> (clip) == frames && get<3> (clip) == source[0]->id ().to_s () &&
	       get<4> (clip) == source[1]->id ().to_s (), "Wrong clip");
	cout << "CLIP " << trial << ' ' << get<0> (clip) << ' ' << get<3> (clip) << ' ' << get<4> (clip) << endl;
	for (unsigned i = 0; i < 2; ++i) {
		check (source[i]->length ().samples () == frames && source[i]->natural_position ().samples () == punch_in, "Source bounds");
		ofstream ref ("input-" + to_string (trial) + "-" + to_string (i) + ".f32", ios::binary);
		ref.write (reinterpret_cast<const char*> (p.reference[i].data ()), frames * sizeof (Sample));
		ref.close ();
		check (!!ref, "Writing input failed");
		cout << "WAV " << trial << ' ' << i << ' ' << file_checksum (*source[i]) << endl;
	}
}

#ifdef RECORD_GUARD_COLD
#include "record_guard_cold.h"
#else
void exercise (Session& s, int stage)
{
	if (!stage) {
		setup (s);
	}
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (track && s.naudiotracks () == 1, "Missing Voice");
	auto ace = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (0));
	auto delayed = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (1));
	check (ace && delayed && ace->enabled () && delayed->enabled () && ace->plugin ()->unique_id () == compressor &&
	       delayed->plugin ()->unique_id () == delay && control (*ace, 4)->automation_playback (), "Plugin chain");
	if (stage) {
		wait_until (s, "Reload timeout", [&] { return quiet (s); });
		replay_history (s, *track, 2);
		save (s, "reopened");
		return;
	}
	if (ifstream (".order-control") || ifstream (".stale-control")) {
		order_control (s, *track, !!ifstream (".stale-control"));
		return;
	}
	// With a block of 256, 3805 + 82 * 256 lands exactly at 24516 + 281.
	// Starting one frame earlier makes the last frame need another cycle.
	bool const last_frame = !!ifstream (".last-frame");
	samplepos_t const locate = ifstream (".aligned") ? 3805 : (last_frame || ifstream (".plus-one")) ? 3804 : cue;
	auto const action = ifstream (".short-stop") ? Action::AtPunchOut :
	                    (last_frame || ifstream (".one-before")) ? Action::OneBlockEarly :
	                    ifstream (".direct") ? Action::DirectLocate :
	                    ifstream (".on-history") ? Action::OnHistory :
	                    ifstream (".on-pass") ? Action::OnPass : Action::NextTake;
	bool const pair = action == Action::NextTake || action == Action::OnPass || action == Action::OnHistory;
	const bool barrier = !!ifstream (".barrier");
	track->monitoring_control ()->set_value (MonitorInput, PBD::Controllable::NoGroup);
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		s.request_locate (locate, true, MustStop);
		if (barrier) {
			s.adjust_capture_buffering ();
			s.adjust_playback_buffering ();
		}
	}
	s.set_all_tracks_record_enabled (true);
	auto const block = s.get_block_size ();
	check (track->input ()->audio (0)->connected_to ("system:capture_5") &&
	       track->input ()->audio (1)->connected_to ("system:capture_8") &&
	       track->output ()->audio (0)->connected_to (s.master_out ()->input ()->audio (0).get ()) &&
	       track->output ()->audio (1)->connected_to (s.master_out ()->input ()->audio (1).get ()), "Routing incomplete");
	uint32_t remaining = 0;
	auto ready = [&] {
		remaining = s.engine ()._init_countdown;
		return quiet (s) && s.transport_sample () == locate && track->rec_enable_control ()->get_value () > 0 &&
		       track->input ()->connected_latency (false) == 73 + block * 3 / 4 + 16 &&
		       s.worst_output_latency () == 31 + block / 4 + 16 &&
		       delayed->signal_latency () == 37 && track->signal_latency () == 37;
	};
	wait_until (s, "Early readiness timeout", ready);
	check (track->alignment_style () == ExistingMaterial, "Alignment changed");
	auto const startup = remaining;
	auto first = capture (s, *track, *ace, action, locate);
	Take second;
	if (pair) {
		wait_until (s, "Rapid locate timeout", ready);
		second = capture (s, *track, *ace, Action::FinalStop, locate);
	} else if (action == Action::DirectLocate) {
		check (s.transport_sample () != locate, "Locate was accepted");
		cout << "CONTROL rejected-Locate " << s.transport_sample () << endl;
	}
	cout << "READY " << block << " startup-left " << startup << endl;
	auto clips = snapshot (*track);
	verify_take (first, 1, action == Action::AtPunchOut || action == Action::OneBlockEarly, clips);
	if (pair) {
		verify_take (second, 2, false, clips);
	}
	check (clips.size () == (pair ? 2u : 1u) && s.undo_depth () == clips.size (), "Wrong take count");
	save (s, "pair");
}
#endif
#endif
