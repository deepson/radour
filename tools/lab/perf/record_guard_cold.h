// SPDX-License-Identifier: GPL-3.0-or-later
// Cold-start regression. No artificial DiskWriter state or direct calls to seek().
// The stale transition is driven entirely through Session and the Dummy ports.
static_assert (atomic<samplepos_t>::is_always_lock_free, "RecordInfo must use lock-free atomics");

struct ColdTrace {
	atomic<bool> deferred {false}, prepared {false}, playback {false}, resumed {false};
	atomic<bool> missing {false};
	atomic<unsigned> starts {0};
	atomic<samplepos_t> origin {-1};
	int startup = -1;
	samplepos_t initial_first = -1, initial_last = -1;
	samplepos_t resumed_first = -1, resumed_last = -1;
	samplepos_t first = -1, last = -1;
	samplecnt_t input = -1, output = -1;
	samplepos_t published = -1;
	bool writing = false;
};

struct ColdPlan {
	samplepos_t locate;
	samplecnt_t delta;
	samplepos_t publish;
	bool running;
};

void start_cold (Session& s, const ColdPlan& plan, ColdTrace& state)
{
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		s.request_locate (plan.locate, true, MustStop);
		s.adjust_capture_buffering ();
		s.adjust_playback_buffering ();
	}
	observe ("No postponed EndRoll", [&] { return state.deferred.load (); });
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		check (has_stop (s) && s.get_record_enabled (), "Missed deferred stop");
		// Replace EndRoll. StartRoll now runs before the deferred adjustments.
		s.request_stop (false, false);
		s.request_roll ();
	}
	observe ("No resumed roll", [&] { return state.resumed.load (); });
	if (state.missing) {
		// Old engine: avoid calling optional::value() at the first audio frame.
		s.request_stop ();
		wait_until (s, "Pre-punch stop timeout", [&] { return quiet (s); });
		throw runtime_error ("DiskWriter lost the armed origin after seek");
	}
}

void exercise (Session& s, int stage)
{
	if (!stage) {
		setup (s);
	}
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (track && s.naudiotracks () == 1, "Missing Voice");
	if (stage) {
		wait_until (s, "Reload timeout", [&] { return quiet (s); });
		replay_history (s, *track, 2);
		save (s, "reopened");
		return;
	}
	auto ace = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (0));
	auto delayed = dynamic_pointer_cast<PluginInsert> (track->nth_plugin (1));
	check (ace && delayed && ace->enabled () && delayed->enabled () && ace->plugin ()->unique_id () == compressor &&
	       delayed->plugin ()->unique_id () == delay && control (*ace, 4)->automation_playback (), "Plugin chain");
	auto const block = s.get_block_size ();
	samplecnt_t const input = 73 + 3 * block / 4 + 16;
	samplecnt_t const output = 31 + block / 4 + 16 + 37;
	auto& w = *track->_disk_writer;
	ColdPlan plan {cue, 0, -1, false};
	if (ifstream (".before")) {
		plan.delta = 17;
	} else if (ifstream (".after") || ifstream (".shrink")) {
		plan.publish = cue + block;
		plan.delta = ifstream (".after") ? 16 : -16;
	} else if (ifstream (".edge")) {
		// At B=64 the initial input delay is 137. From this cycle the
		// first usable sample moves to frame zero of the next block.
		check (block == 64, "Edge needs B=64");
		plan.publish = punch_in + 128;
		plan.delta = -9;
	} else if (ifstream (".running")) {
		plan.publish = punch_in + 4096;
		plan.delta = 16;
		plan.running = true;
	} else if (ifstream (".near")) {
		plan.locate = punch_in - 1;
	} else {
		check (!!ifstream (".fixed"), "Unknown cold test");
	}
	track->monitoring_control ()->set_value (MonitorInput, PBD::Controllable::NoGroup);
	s.set_all_tracks_record_enabled (true);
	auto ready = [&] (samplecnt_t latency) {
		return quiet (s) && track->rec_enable_control ()->get_value () > 0 &&
		       track->input ()->connected_latency (false) == latency && w.capture_offset () == latency &&
		       w.playback_offset () == output && delayed->signal_latency () == 37 && track->signal_latency () == 37;
	};
	wait_until (s, "Initial routing or latency", [&] { return ready (input); });
	check (track->alignment_style () == ExistingMaterial &&
	       track->input ()->audio (0)->connected_to ("system:capture_5") &&
	       track->input ()->audio (1)->connected_to ("system:capture_8"), "Unexpected input");
	auto trace = make_shared<ColdTrace> ();
	// The Dummy backend normally reports changes from the audio thread.
	// Resolve both ports before roll. Publish only their latency from the
	// callback, then request the regular engine update for the next block.
	auto backend = s.engine ().current_backend ();
	array<PortEngine::PortPtr, 2> ports {backend->get_port_by_name ("system:capture_5"),
	                                    backend->get_port_by_name ("system:capture_8")};
	check (ports[0] && ports[1], "Missing Dummy capture ports");
	auto change = [&s, &w, trace, backend, ports, plan] {
		trace->published = s.transport_sample ();
		trace->writing = w._was_recording;
		LatencyRange range;
		range.min = range.max = 73 + plan.delta;
		for (auto const& port : ports) {
			backend->set_latency_range (port, false, range);
		}
		s.engine ().queue_latency_update (false);
		s.engine ().queue_latency_update (true);
	};
	PBD::ScopedConnectionList signals;
	w.RecordInfo.connect_same_thread (signals, [trace] (samplepos_t start, samplecnt_t length) {
		if (!length) {
			trace->origin = start;
			++trace->starts;
		}
	});
	Session::SendFeedback.connect_same_thread (signals, [&s, &w, trace, plan, change] {
		if (has_stop (s)) {
			trace->deferred = true;
		}
		auto const pos = s.transport_sample ();
		if (!s.transport_state_rolling () || pos > punch_out) {
			return;
		}
		auto const work = s.post_transport_work ();
		if (work && work != Session::PostTransportAdjustPlaybackBuffering &&
		    work != Session::PostTransportAdjustCaptureBuffering) {
			return;
		}
		// The two adjustments also take process_lock. Never sample a concurrent
		// non-realtime stop or locate. All samples are read-only.
		// rolling (4), armed (2) and can_record (1)
		bool const valid = w._last_possibly_recording == 7 && w._capture_start_sample == punch_in;
		if (work == Session::PostTransportAdjustCaptureBuffering && valid && !trace->prepared) {
			trace->initial_first = w._first_recordable_sample;
			trace->initial_last = w._last_recordable_sample;
			trace->startup = s.engine ()._init_countdown;
			trace->prepared = true;
			if (plan.delta && plan.publish < 0) {
				change ();
			}
		}
		if (work == Session::PostTransportAdjustPlaybackBuffering && valid && trace->prepared) {
			trace->playback = true;
		}
		if (work || pos <= plan.locate) {
			return;
		}
		if (!trace->resumed) {
			trace->resumed_first = w._first_recordable_sample;
			trace->resumed_last = w._last_recordable_sample;
			trace->missing = !valid;
			trace->resumed = true;
		}
		if (valid && pos == plan.publish && trace->published < 0) {
			change ();
		}
		if (w._was_recording && trace->first == -1) {
			trace->first = w._first_recordable_sample;
			trace->last = w._last_recordable_sample;
			trace->input = w.capture_offset ();
			trace->output = w.playback_offset ();
		}
	});
	auto first = capture (s, *track, *ace, Action::NextTake, plan.locate,
	                      [&] { start_cold (s, plan, *trace); }, plan.running ? 0 : plan.delta);
	signals.drop_connections ();
	cout << "COLD " << block << " cue " << plan.locate << " startup " << trace->startup
	     << " prepared " << trace->initial_first << " " << trace->initial_last
	     << " resumed " << trace->resumed_first << " " << trace->resumed_last
	     << " actual " << trace->first << " " << trace->last
	     << " offsets " << trace->input << " " << trace->output
	     << " change " << trace->published << " writing " << trace->writing
	     << " starts " << trace->starts << " origin " << trace->origin << endl;
	check (trace->prepared && trace->playback && trace->resumed, "Unproven transition order");
	check (trace->starts == 1 && trace->origin == punch_in, "RecordInfo");
	wait_until (s, "Next take not ready", [&] {
		return ready (input + plan.delta) && s.transport_sample () == plan.locate;
	});
	auto second = capture (s, *track, *ace, Action::FinalStop, plan.locate);
	auto clips = snapshot (*track);
	check (clips.size () == 2 && s.undo_depth () == 2, "Wrong take count");
	verify_take (first, 1, false, clips);
	verify_take (second, 2, false, clips);
	save (s, "pair");
}
