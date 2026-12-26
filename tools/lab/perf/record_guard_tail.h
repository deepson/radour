// SPDX-License-Identifier: GPL-3.0-or-later
// Included only by the two-role, realtime Dummy regression.
using Roles = array<shared_ptr<AudioTrack>, 2>;
using Offsets = array<samplecnt_t, 2>;
using Ports = array<array<PortEngine::PortPtr, 2>, 2>;

struct TailPlan {
	samplepos_t locate, target;
	Offsets before, after;
	bool abort, repeat, cancel;
};

struct TailPass {
	atomic<int> stop {0}, sent {0};
	atomic<bool> missed {false}, ready {false};
	atomic<int> pass {0}, save {0}, xruns {0};
	bool gap = false, changed = false;
	samplepos_t last = 0;
	Offsets copied {}, offsets {};
	array<array<array<Sample, duration>, 2>, 2> reference;
};

void publish (Session& s, const Ports& ports, const Offsets& delta)
{
	auto backend = s.engine ().current_backend ();
	for (unsigned r = 0; r < 2; ++r) {
		LatencyRange range;
		range.min = range.max = 73 + delta[r];
		for (auto const& port : ports[r]) {
			backend->set_latency_range (port, false, range);
		}
	}
	s.engine ().queue_latency_update (false);
	s.engine ().queue_latency_update (true);
}

void take (Session& s, const Roles& tracks, const Ports& ports, const TailPlan& plan, bool punch)
{
	auto const block = s.get_block_size ();
	samplecnt_t const base = 73 + block * 3 / 4 + 16;
	Offsets const latency {base + plan.before[0], base + plan.before[1]};
	auto const start = punch ? punch_in : plan.locate;
	s.request_locate (plan.locate, true, MustStop);
	s.set_all_tracks_record_enabled (true);
	wait_until (s, "Locate/latency timeout", [&] {
		if (!quiet (s) || s.transport_sample () != plan.locate) {
			return false;
		}
		for (unsigned r = 0; r < 2; ++r) {
			auto& tr = *tracks[r];
			if (!tr._disk_writer->record_enabled () || tr._disk_writer->capture_offset () != latency[r] ||
			    tr.input ()->connected_latency (false) != latency[r] || !tr.write_source (0) || !tr.write_source (1)) {
				return false;
			}
		}
		return true;
	});
	array<array<shared_ptr<AudioFileSource>, 2>, 2> files;
	array<array<shared_ptr<AudioPort>, 2>, 2> inputs;
	auto const depth = s.undo_depth ();
	for (unsigned r = 0; r < 2; ++r) {
		auto& tr = *tracks[r];
		for (unsigned i = 0; i < 2; ++i) {
			files[r][i] = tr.write_source (i);
			inputs[r][i] = tr.input ()->audio (i);
			check (!files[r][i]->length ().samples (), "Reused nonempty WAV");
		}
	}
	auto p = make_shared<TailPass> ();
	p->last = plan.locate;
	PBD::ScopedConnectionList signals;
	s.RecordPassCompleted.connect_same_thread (signals, [p] { ++p->pass; });
	s.SaveSessionRequested.connect_same_thread (signals, [p] (const string&) { ++p->save; });
	s.maybe_enable_record (false);
	s.Xrun.connect_same_thread (signals, [p] (samplepos_t sample) { if (sample >= 0) ++p->xruns; });
	// Require the public UI command to be in the queue BEFORE the next
	// callback. An overloaded control thread cannot cause a false pass.
	InternalSend::CycleStart.connect_same_thread (signals, [p] (pframes_t) {
		if (p->stop > p->sent) {
			p->missed = true;
		}
	});
	Session::SendFeedback.connect_same_thread (signals, [&s, p, inputs, latency, ports, tracks, block, start, plan, punch] {
		if (p->ready) {
			return;
		}
		if (p->sent && quiet (s)) {
			p->ready = true;
			return;
		}
		if (!s.transport_state_rolling ()) {
			return;
		}
		auto const pos = s.transport_sample ();
		if (pos <= p->last) {
			return;
		}
		if (plan.before != plan.after && !p->changed && pos >= punch_in + 4096) {
			if (!tracks[0]->_disk_writer->_was_recording || !tracks[1]->_disk_writer->_was_recording) {
				p->gap = true;
			}
			publish (s, ports, plan.after);
			p->changed = true;
		}
		for (unsigned r = 0; r < 2; ++r) {
			// Pre-insert: route and writer both include playback offset.
			// The real arrival time of each channel includes only its input delay.
			auto const begin = start + latency[r];
			auto const from = max<samplepos_t> (pos - block, begin);
			auto const to = min (pos, punch ? punch_out + latency[r] : plan.target);
			if (to > from) {
				if (from != begin + p->copied[r] || Port::cycle_nframes () != block || to - begin > duration) {
					p->gap = true;
					continue;
				}
				for (unsigned i = 0; i < 2; ++i) {
					copy_n (inputs[r][i]->_data + (from - (pos - block)), to - from, p->reference[r][i].data () + p->copied[r]);
				}
				p->copied[r] += to - from;
			}
		}
		p->last = pos;
		if (!p->stop && pos >= plan.target) {
			if (pos != plan.target || s.actively_recording () != (!punch || pos < punch_out)) {
				p->missed = true;
			}
			for (unsigned r = 0; r < 2; ++r) {
				p->offsets[r] = tracks[r]->_disk_writer->capture_offset ();
			}
			p->stop = 1;
		} else if (plan.cancel && p->stop == 1 && pos == plan.target + block) {
			p->stop = 2;
		}
	});
	s.request_roll ();
	observe ("No target", [&] { return p->stop || p->xruns; });
	s.request_stop (plan.abort && !plan.cancel, plan.repeat);
	if (plan.repeat) {
		s.request_stop ();
	}
	p->sent = 1;
	if (plan.cancel) {
		observe ("No delayed abort window", [&] { return p->stop == 2 || p->ready || p->xruns; });
		check (p->stop == 2, "Stop completed before abort");
		s.request_stop (true, true);
		p->sent = 2;
	}
	observe ("Stop timeout", [&] { return p->ready || p->xruns; });
	check (!p->xruns && !s.capture_xruns (), "Xrun");
	check (!p->missed && !p->gap && p->changed == (plan.before != plan.after), "Missed stop, latency change or input cycle");
	signals.drop_connections ();
	cout << "STOP " << start << ' ' << plan.target << ' ' << p->last << ' ' << s.transport_sample () << ' ' << p->pass
	     << ' ' << p->save << ' ' << depth << ' ' << s.undo_depth () << endl;
	check (p->pass == !plan.abort && p->save == 1 && s.undo_depth () == depth + !plan.abort && !s.redo_depth (), "Stop signals/history");
	for (unsigned r = 0; r < 2; ++r) {
		auto const clips = snapshot (*tracks[r]);
		check (clips.size () == s.undo_depth () && p->offsets[r] == base + plan.after[r], "Latency or role count");
		if (plan.abort) {
			continue;
		}
		auto const& clip = clips.at (depth);
		auto const frames = get<2> (clip);
		cout << "ROLE " << start << ' ' << tracks[r]->name () << ' ' << latency[r] << ' ' << p->offsets[r] << ' ' << frames
		     << ' ' << p->copied[r] << ' ' << get<0> (clip) << ' ' << get<3> (clip) << ' ' << get<4> (clip) << endl;
		check (get<1> (clip) == start && frames > 0 && frames == p->copied[r] && get<3> (clip) == files[r][0]->id ().to_s () &&
		       get<4> (clip) == files[r][1]->id ().to_s (), "Region mismatch");
		for (unsigned i = 0; i < 2; ++i) {
			auto const& src = *files[r][i];
			check (src.length ().samples () == frames && src.natural_position ().samples () == start, "Source mismatch");
			auto const id = src.id ().to_s ();
			ofstream ref ("input-" + id + ".f32", ios::binary);
			ref.write (reinterpret_cast<const char*> (p->reference[r][i].data ()), frames * sizeof (Sample));
			ref.close ();
			check (!!ref, "Writing reference failed");
			cout << "MEDIA " << id << ' ' << file_checksum (src) << endl;
		}
	}
}

void exercise (Session& s, int stage)
{
	TailPlan plan {};
	ifstream config ("tail.txt");
	check (!!(config >> plan.locate >> plan.target >> plan.before[0] >> plan.before[1] >> plan.after[0] >> plan.after[1]
	                 >> plan.abort >> plan.repeat >> plan.cancel), "Missing plan");
	array<string, 4> names {"system:capture_5", "system:capture_8", "system:capture_3", "system:capture_6"};
	if (!stage) {
		setup (s);
		auto created = s.new_audio_track (2, 2, nullptr, 1, "Partner", PresentationInfo::max_order, Normal, false);
		check (created.size () == 1, "Partner creation");
		auto tr = created.front ();
		tr->set_align_choice (UseExistingMaterial, true);
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		for (unsigned i = 0; i < 2; ++i) {
			check (!tr->input ()->connect (tr->input ()->audio (i), names[i + 2]), "Partner routing");
		}
	}
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	Roles tracks {dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice")),
	              dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Partner"))};
	check (tracks[0] && tracks[1] && s.naudiotracks () == 2, "Two roles required");
	auto ace = dynamic_pointer_cast<PluginInsert> (tracks[0]->nth_plugin (0));
	auto delayed = dynamic_pointer_cast<PluginInsert> (tracks[0]->nth_plugin (1));
	check (ace && delayed && ace->enabled () && delayed->enabled () && ace->plugin ()->unique_id () == compressor &&
	       delayed->plugin ()->unique_id () == delay && control (*ace, 4)->automation_playback (), "Plugin chain");
	wait_until (s, "Setup timeout", [&] { return quiet (s) && delayed->signal_latency () == 37; });
	if (stage) {
		unsigned const count = plan.abort ? 1 : 2;
		array<Clips, 2> full {snapshot (*tracks[0]), snapshot (*tracks[1])};
		check (!s.get_record_enabled () && !s.config.get_punch_in () && !s.config.get_punch_out (), "Cleanup");
		check (!s.restore_history ("Base") && s.undo_depth () == count && !s.redo_depth (), "Reload history");
		for (unsigned i = 0; i < 2 * count; ++i) {
			if (i < count) {
				s.undo (1);
			} else {
				s.redo (1);
			}
			unsigned const n = i < count ? count - i - 1 : i - count + 1;
			for (unsigned r = 0; r < 2; ++r) {
				check (full[r].size () == count && s.undo_depth () == n && s.redo_depth () == count - n &&
				       snapshot (*tracks[r]) == Clips (full[r].begin (), full[r].lower_bound (n)), "Paired undo/redo");
			}
		}
		save (s, "reopened");
		return;
	}
	Ports ports;
	for (unsigned r = 0; r < 2; ++r) {
		check (tracks[r]->alignment_style () == ExistingMaterial, "Wrong alignment");
		tracks[r]->monitoring_control ()->set_value (MonitorInput, PBD::Controllable::NoGroup);
		for (unsigned i = 0; i < 2; ++i) {
			auto const& name = names[2 * r + i];
			ports[r][i] = s.engine ().current_backend ()->get_port_by_name (name);
			check (ports[r][i] && tracks[r]->input ()->audio (i)->connected_to (name), "Missing input");
		}
	}
	{
		PBD::Mutex::Lock lock (s.engine ().process_lock ());
		publish (s, ports, plan.before);
	}
	take (s, tracks, ports, plan, true);
	save (s, "punch");
	s.config.set_punch_in (false);
	s.config.set_punch_out (false);
	take (s, tracks, ports, {42019, 50211, plan.after, plan.after, false, false, false}, false);
	s.set_all_tracks_record_enabled (false);
	wait_until (s, "Disarm timeout", [&] {
		return quiet (s) && !s.get_record_enabled () && !tracks[0]->_disk_writer->record_enabled () &&
		       !tracks[1]->_disk_writer->record_enabled ();
	});
	save (s, "pair");
}
