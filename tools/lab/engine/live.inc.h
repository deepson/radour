// SPDX-License-Identifier: GPL-3.0-or-later
// Surface methods. Invoked by the control owner only, never by JACK.
	std::vector<std::string> physical (bool input, DataType type = DataType::AUDIO) const {
		std::vector<std::string> list;
		if (input) session.engine ().get_physical_inputs (type, list);
		else session.engine ().get_physical_outputs (type, list);
		if (type != DataType::AUDIO) return list;
		// PipeWire virtual devices do not necessarily advertise JackPortIsPhysical.
		{
			std::vector<std::string> all;
			session.engine ().get_ports ("", DataType::AUDIO, input ? IsOutput : IsInput, all);
			for (auto const& name : all) {
				if (session.engine ().port_is_mine (name) ||
				    std::find (list.begin (), list.end (), name) != list.end ()) continue;
				if (input && name.find (":capture_") != std::string::npos) list.push_back (name);
				if (!input && name.size () > 12 && name.substr (name.size () - 12) == ":playback_FL") {
					auto right = name.substr (0, name.size () - 1) + "R";
					if (std::find (all.begin (), all.end (), right) != all.end () &&
					    std::find (list.begin (), list.end (), right) == list.end ()) {
						list.push_back (name);
						list.push_back (right);
					}
				}
			}
		}
		return list;
	}

	// External clients are opt-in per channel. Keep them out of capture
	// defaults, the master pair list and automatic startup connections.
	std::vector<std::string> app_ports (bool input, std::vector<std::string> const& devices, DataType type = DataType::AUDIO) const {
		std::vector<std::string> all, result;
		session.engine ().get_ports ("", type, input ? IsOutput : IsInput, all);
		std::set<std::string> skip (devices.begin (), devices.end ());
		for (auto const& name : all) {
			if (name.find (':') != std::string::npos && !session.engine ().port_is_mine (name)
			    && g_utf8_validate (name.c_str (), name.size (), nullptr) && skip.insert (name).second)
				result.push_back (name);
		}
		std::sort (result.begin (),result.end ());
		if (input && type==DataType::MIDI && session.vkbd_output_port ()) result.push_back (virtual_port);
		if (input && type==DataType::MIDI && session.scene_output_port ()) result.push_back (scene_port);
		return result;
	}

	using Stereo = std::array<std::string, 2>;
	Stereo output;

	// Keep the JACK order within each client. Never combine a mono interface
	// with the first output on the next device.
	std::vector<Stereo> pairs (std::vector<std::string> const& ports) const {
		std::vector<Stereo> result;
		for (size_t i = 0; i + 1 < ports.size (); ++i) {
			auto owner = [] (std::string const& p) { return p.substr (0, p.find (':')); };
			if (owner (ports[i]) != owner (ports[i + 1])) continue;
			result.push_back ({ports[i], ports[i + 1]});
			++i;
		}
		return result;
	}

#include "external_patch.inc.h"

	Json ports () const {
		auto inputs = physical (true), outputs = physical (false);
		auto midi_in = physical (true,DataType::MIDI), midi_out = physical (false,DataType::MIDI);
		return {{"inputs", inputs}, {"outputs", outputs}, {"plugins", plugins},
		        {"app_sources", app_ports (true,inputs)}, {"app_sinks", app_ports (false,outputs)},
		        {"midi_inputs",midi_in}, {"midi_outputs",midi_out},
		        {"midi_sources",app_ports (true,midi_in,DataType::MIDI)}, {"midi_sinks",app_ports (false,midi_out,DataType::MIDI)},
		        {"pairs", pairs (outputs)}, {"active_output", output}};
	}

	void attach_master () {
		auto master = session.master_out ();
		require (master && master->n_inputs ().n_audio () == 2 && master->n_outputs ().n_audio () == 2, "stereo_master_required");
		if (auto monitor=session.monitor_out ()) {
			room_processor ();
			for (int c=0;c<2;++c) {
				auto source=master->output ()->audio (c);
				std::vector<std::string> wired;
				source->get_connections (wired);
				require (wired.size ()==1 && source->connected_to (monitor->input ()->audio (c).get ()),"custom_monitor");
			}
			master=monitor;
		}
		auto available = pairs (physical (false));
		require (!available.empty (), "no_output");
		if (output[0].empty ()) output = available.front ();
		require (std::find (available.begin (), available.end (), output) != available.end (), "no_output");
		auto io = master->output ();
		for (int c = 0; c < 2; ++c) {
			if (!io->audio (c)->connected_to (output[c])) {
				require (!io->audio (c)->connected () && !io->connect (io->audio (c), output[c]), "output_connect");
			}
		}
		owner.await ([&] { return io->audio (0)->connected_to (output[0]) && io->audio (1)->connected_to (output[1]); }, "master connection timeout");
	}

	void select_output (Stereo const& next) {
		auto available = pairs (physical (false));
		require (std::find (available.begin (), available.end (), next) != available.end (), "no_output");
		auto io = (session.monitor_out () ? session.monitor_out () : session.master_out ())->output ();
		auto previous = output;
		// Follow only the same stereo pair as the master. An independently
		// routed click (e.g. headphones) must keep its own connections.
		auto click = session.click_io ();
		auto port = click ? click->nth (0) : nullptr;
		std::vector<std::string> links;
		if (port) port->get_connections (links);
		bool follow = links.size () == 2 && port->connected_to (previous[0]) && port->connected_to (previous[1]);
		auto detach = [&] (Stereo const& old) {
			for (int c = 0; c < 2; ++c) {
				if (follow && port->connected_to (old[c])) {
					require (!click->disconnect (port, old[c]), "output_connect");
				}
				if (io->audio (c)->connected_to (old[c])) {
					require (!io->disconnect (io->audio (c), old[c]), "output_connect");
				}
			}
			owner.await ([&] { return !io->audio (0)->connected_to (old[0]) && !io->audio (1)->connected_to (old[1]); });
		};
		if (previous != next) {
			detach (previous);
			output = next;
		}
		auto attach = [&] {
			attach_master ();
			if (follow) for (auto const& sink : output) {
				if (!port->connected_to (sink)) require (!click->connect (port, sink), "output_connect");
			}
		};
		try {
			attach ();
		} catch (Rejected const&) {
			if (previous != next) {
				detach (next);
				output = previous;
				attach ();
			}
			throw;
		}
		await_graph ();
	}

	uint32_t take_write_errors = 0;

	// Read existing bridge counters twice on the command owner. The UI's
	// metering poll can miss a whole short take or report earlier playback.
	// These are calls, never input samples or JACK xruns.
	struct TakeCounters {
		WindowsAudio vst, ace;
		void read () {
			vst = query_windows_audio ();
			ace.measured = native_audio.enabled;
			if (ace.measured) {
				ace.late = native_audio.late.load ();
				ace.skipped = native_audio.skipped.load ();
				ace.failed = native_audio.failed.load ();
			}
		}

		Json since (TakeCounters const& before) const {
			Json result = Json::object ();
			auto add = [&] (char const* key, WindowsAudio const& from, WindowsAudio const& to) {
				if (!from.measured || !to.measured || to.late < from.late || to.skipped < from.skipped) return;
				result[key] = {{"late", to.late - from.late}, {"skipped", to.skipped - from.skipped},
				               {"failed", to.failed}};
			};
			add ("vst", before.vst, vst);
			add ("ace", before.ace, ace);
			return result;
		}
	} take_begin, take_end;

	fs::path journal () const {
		return file.path ().parent_path () / ".dawlab-recording.json";
	}

	// Pin the inode until this take is resolved. A pathname or an old inode
	// number alone cannot distinguish a replacement journal after unlink.
	// All operations run on the command owner in the locked working copy.
	struct TakeJournal {
		int pin = -1;
		struct stat written {};
		TakeJournal () = default;
		TakeJournal (TakeJournal const&) = delete;
		TakeJournal& operator= (TakeJournal const&) = delete;
		~TakeJournal () { release (); }

		void release () {
			if (pin >= 0) ::close (pin);
			pin = -1;
		}

		bool create (fs::path const& path, std::string const& body) {
			require (pin < 0, "recovery_required");
			pin = ::open (path.c_str (), O_CREAT | O_EXCL | O_CLOEXEC | O_WRONLY, 0600);
			if (pin < 0) return false;
			int fd = ::fcntl (pin, F_DUPFD_CLOEXEC, 3);
			bool const complete = fd >= 0 &&
			                      ::write (fd, body.data (), body.size ()) == static_cast<ssize_t> (body.size ()) &&
			                      ::fsync (fd) == 0;
			bool const closed = fd >= 0 && ::close (fd) == 0;
			return ::fstat (pin, &written) == 0 && complete && closed;
		}

		bool retire (fs::path const& path, fs::path const& archive = {}) {
			struct stat current {};
			bool const owned = pin >= 0 && S_ISREG (written.st_mode) &&
			                   ::lstat (path.c_str (), &current) == 0 &&
			                   current.st_dev == written.st_dev && current.st_ino == written.st_ino &&
			                   current.st_size == written.st_size &&
			                   current.st_ctim.tv_sec == written.st_ctim.tv_sec &&
			                   current.st_ctim.tv_nsec == written.st_ctim.tv_nsec;
			bool const done = owned && (archive.empty () ? ::unlink (path.c_str ()) == 0
			                                              : ::rename (path.c_str (), archive.c_str ()) == 0);
			release ();
			return done;
		}
	} take_journal;

	bool prepare_recovery () {
		Json entries=Json::array ();
		for (auto const& lane:take_lanes) {
			auto audio=std::dynamic_pointer_cast<AudioTrack> (lane.track);
			Json paths=Json::array ();
			uint32_t n=audio ? audio->n_inputs ().n_audio () : 1;
			for (uint32_t i=0;i<n;++i) {
				std::shared_ptr<FileSource> media;
				if (lane.midi ()) media=midi_writer->write_source ();
				else if (audio) media=audio->write_source (i);
				if (!media) throw std::runtime_error ("no capture source");
				auto relative=fs::relative (media->path (),file.path ().parent_path ());
				if (relative.empty () || *relative.begin ()!="interchange") {
					throw std::runtime_error ("capture outside session");
				}
				paths.push_back (relative.string ());
			}
			entries.push_back ({{"track",lane.track->id ().to_s ()},{"midi",lane.midi ()},
			                    {"path",paths.at (0)},{"paths",paths},{"rate",session.sample_rate ()},
			                    {"start",punch},{"residual",lane.midi () ? 0 : correction}});
		}
		auto body=(entries.size ()==1 ? entries.at (0) : Json {{"captures",entries}}).dump ();
		if (body.size ()>32768) throw std::runtime_error ("capture journal too large");
		return take_journal.create (journal (), body);
	}

	// Registration, routing and latency propagation can extend over several
	// callbacks. A completed locate alone does not mean the graph is ready.
	void await_graph () {
		auto& engine = session.engine ();
		auto const block = session.get_block_size ();
		auto const quiet = session.sample_rate () * std::min<size_t> (tracks->size (), 256) / 1000;
		auto const settle = std::max<samplecnt_t> (4 * block, quiet);
		auto since = engine.processed_samples ();
		auto xruns = session.get_xrun_count ();
		owner.await ([&] {
			if (xruns != session.get_xrun_count ()) {
				xruns = session.get_xrun_count ();
				since = engine.processed_samples ();
			}
			return engine.processed_samples () >= since + settle && (stopped () || session.transport_rolling ());
		}, "unstable JACK graph");
	}

	void await_track_cycle () {
		// new_audio_track registers ports under the process lock.
		// Give it most of an engine cycle, instead of racing the next JACK
		// callback. Only the command owner can wait, never the audio thread.
		auto const block = session.get_block_size ();
		auto const elapsed = session.engine ().samples_since_cycle_start ();
		if (elapsed > block / 4 && elapsed < block) {
			auto const us = 1000000LL * (block - elapsed) / session.sample_rate ();
			std::this_thread::sleep_for (std::chrono::microseconds (us));
		}
	}

	void connect_disk_track (std::shared_ptr<AudioTrack> const& track) {
		// Session::auto_connect skips routing to the master if there is no
		// physical port (a fully virtual PipeWire graph, for example).
		for (int c = 0; c < 2; ++c) {
			auto dst = session.master_out ()->input ()->audio (c);
			auto out = track->output ();
			if (!out->audio (c)->connected_to (dst.get ())) {
				out->connect (out->audio (c), dst->name ());
			}
		}
		auto monitor = track->monitoring_control ();
		session.set_control (monitor, MonitorDisk, PBD::Controllable::NoGroup);
		owner.await ([&] {
			return monitor->monitoring_choice () == MonitorDisk
			    && track->output ()->audio (0)->connected_to (session.master_out ()->input ()->audio (0).get ())
			    && track->output ()->audio (1)->connected_to (session.master_out ()->input ()->audio (1).get ());
		}, "monitor disk timeout");
	}

	bool capture_eligible (std::shared_ptr<AudioTrack> const& t) const {
		return t && t->active () && t->n_inputs ().n_audio () >= 1 && t->n_inputs ().n_audio () <= 8 && t->playlist ()
		    && !t->playlist ()->frozen () && !t->playlist ()->shared () && t->can_be_record_enabled ()
		    && t->monitoring_control () && (!(t->monitoring_control ()->monitoring_choice () & MonitorInput)
		        || t->input ()->audio (0)->connected ())
		    && t->id ().to_s () != film_route () && session.config.get_record_mode () != RecNonLayered;
	}

	bool midi_eligible (std::shared_ptr<MidiTrack> const& t) const {
		return t && t->active () && t->n_inputs ().n_midi ()==1 && t->playlist ()
		    && !t->playlist ()->frozen () && !t->playlist ()->shared () && t->can_be_record_enabled ()
		    && t->monitoring_control ();
	}

	void propose_take () {
		if (take_lanes.size ()==1 && take_lanes.front ().replacement) {
			auto const& lane=take_lanes.front ();
			if (lane.layers.empty ()) return;
			history.resize (cursor);
			history.push_back ({[this,cut=lane.replacement] (double v) {
				require (stopped () && !capture && !armed () && requested_scene<0,"protected_take");
				cut->apply (bool (v));
				session.set_dirty ();
			},0,1});
			++cursor;
			return;
		}
		// Native recording already inserted these layers. Resolve the whole
		// group by ID before mutating, remove top first, restore oldest first.
		std::vector<TakeLane> saved;
		for (auto& lane:take_lanes) {
			if (lane.layers.empty ()) continue;
			lane.ports.clear ();
			lane.before.clear ();
			lane.new_group=lane.playlist->pgroup_id ();
			saved.push_back (std::move (lane));
		}
		if (saved.empty ()) return;
		history.resize (cursor);
		history.push_back ({[this,group=std::move (saved)] (double v) mutable {
			require (stopped () && !capture && requested_scene<0,"protected_take");
			for (auto& lane:group) {
				auto const& pl=lane.playlist;
				require (lane.track->playlist ()==pl && !pl->frozen () &&
				         lane.track->freeze_state ()!=Track::Frozen,"protected_take");
				std::map<std::string,std::shared_ptr<Region>> current;
				auto list=pl->region_list ();
				for (auto const& item:*list) current.emplace (item->id ().to_s (),item);
				for (auto& take:lane.layers) {
					auto it=current.find (take->id ().to_s ());
					if (v) require (it==current.end (), "take_conflict");
					else {
						require (it!=current.end () && !it->second->locked (), "take_conflict");
						take=it->second;
					}
				}
			}
			for (auto& lane:group) lane.playlist->freeze ();
			for (auto& lane:group) {
				if (v) {
					for (auto const& r:lane.layers) lane.playlist->add_region (r,r->position ());
				} else {
					for (auto i=lane.layers.rbegin ();i!=lane.layers.rend ();++i) lane.playlist->remove_region (*i);
				}
				if (lane.old_group!=lane.new_group) lane.playlist->set_pgroup_id (v ? lane.new_group : lane.old_group);
			}
			for (auto& lane:group) lane.playlist->thaw ();
			session.set_dirty ();
		},0,1});
		++cursor;
	}

	// Private meter payload for the local desktop only. Never persist these
	// samples in snapshots, public session status or the take journal.
	void append_trace (Json& result) {
		std::array<float,32768> samples;
		Json extra=Json::array ();
		for (size_t i=0;i<traces.size ();++i) {
			uint64_t offset=0;
			auto n=traces[i] ? traces[i]->read (samples.data (),samples.size (),offset) : 0;
			Json packet=nullptr;
			if (n) {
				std::unique_ptr<gchar,decltype (&g_free)> data (
					g_base64_encode (reinterpret_cast<guchar const*> (samples.data ()), n*sizeof (float)), &g_free);
				packet={{"offset",offset},{"skip",correction},{"data",data.get ()}};
			}
			if (i==0) result["trace"]=std::move (packet);
			else extra.push_back (std::move (packet));
		}
		if (!extra.empty ()) result["trace_channels"]=std::move (extra);
	}

    // Same native GUI feed as gtk2_ardour/midi_view.cc. The disk writer
    // provides timeline sample times for notes actually accepted for capture.
    // Drain on the UI worker only. Never reconstruct notes from keypresses.
    void append_midi_trace (Json& result) {
        auto instrument=midi_writer;
        if (!instrument) return;
        auto buffer=instrument->get_gui_feed_buffer ();
        if (!buffer) return;
        Json events=Json::array ();
        for (auto i=buffer->begin ();i!=buffer->end ();++i) {
            auto const& e=*i;
            if (e.size ()!=3 || !e.buffer ()) continue;
            auto p=e.buffer ();
            auto op=p[0]&240;
            if (op!=0x80 && op!=0x90 && !(op==0xb0 && (p[1]==120 || p[1]==123))) continue;
            if (p[1]>127 || p[2]>127) continue;
            if (events.size ()==2048) break;
            events.push_back (Json::array ({e.time (),p[0],p[1],p[2]}));
        }
        if (!events.empty ()) result["midi_preview"]=std::move (events);
    }

	void attach_trace (TakeLane& lane) {
		std::shared_ptr<DiskWriter> writer;
		lane.track->foreach_processor ([&] (std::weak_ptr<Processor> p) {
			if (!writer) writer = std::dynamic_pointer_cast<DiskWriter> (p.lock ());
		});
		if (!writer) {traces.resize (traces.size ()+lane.track->n_inputs ().n_audio ()); return;}
		std::vector<std::shared_ptr<CapturePreview>> queues;
		for (uint32_t i=0;i<lane.track->n_inputs ().n_audio ();++i)
			queues.push_back (std::make_shared<CapturePreview> ());
		PBD::Mutex::Lock lock (session.engine ().process_lock ());
		if (writer->set_capture_previews (queues)) {
			traces.insert (traces.end (),queues.begin (),queues.end ());
			lane.writer=writer;
		} else traces.resize (traces.size ()+queues.size ());
	}

// Match Session::preroll_samples: a bar uses the local metric at the
// requested record point. Keep the preference per GPUI window.
samplecnt_t lead_length (std::string const& lead, samplepos_t at) const {
    samplecnt_t length;
    if (lead=="bar" || lead=="bars") {
        auto const& m=Temporal::TempoMap::use ()->metric_at (Temporal::timepos_t (at));
        length=m.samples_per_bar (session.sample_rate ())*(lead=="bar"?1:2);
    } else {
        require (lead=="half" || lead=="one" || lead=="two" || lead=="five","invalid_lead");
        auto rate=session.sample_rate ();
        length=lead=="half" ? rate/2 : rate*(lead=="one"?1:lead=="two"?2:5);
    }
    return std::min<samplecnt_t> (at,length);
}

void connect_click () {
    auto click = session.click_io ();
    require (click && click->nth (0), "no_click");
    // Leave an existing custom click bus alone.
    if (!click->connected ()) {
        for (auto const& sink : output)
            require (!click->connect (click->nth (0), sink), "output_connect");
    }
}

	bool capture_inputs_ready () const {
		if (temporary_input) return capture->input ()->audio (0)->connected_to (source);
		return std::all_of (take_lanes.begin (),take_lanes.end (),[] (TakeLane const& lane){return lane.wired ();});
	}

	void select_writers (std::string const& input, std::string const& destination) {
		take_lanes.clear ();
		midi_writer.reset ();
		temporary_input=false;
		track_take=!destination.empty ();
		bool const batch=input.rfind ("@TAKES:",0)==0;
		bool const patched=input.rfind ("@CHANNELS:",0)==0;
		auto entries=Json::array ();
		if (batch) {
			entries=Json::parse (input.substr (7),nullptr,false);
			require (track_take && entries.is_array () && entries.size ()>=2 && entries.size ()<=9 &&
			         entries[0].is_object () && entries[0].contains ("id") && entries[0]["id"]==destination,"invalid_track");
		} else if (patched) {
			auto ports=Json::parse (input.substr (10),nullptr,false);
			require (track_take && ports.is_array () && ports.size ()>=1 && ports.size ()<=8,"invalid_port");
			entries.push_back ({{"id",destination},{"ports",ports}});
		} else if (input==midi_take) {
			require (track_take && !correction,"invalid_track");
			entries.push_back ({{"id",destination},{"midi",true}});
		} else {
			auto available=physical (true);
			require (std::find (available.begin (),available.end (),input)!=available.end (),"no_input");
			if (!track_take) {
				temporary_input=true;
				return;
			}
			entries.push_back ({{"id",destination},{"ports",Json::array ({input})}});
		}

		size_t channels=0;
		std::set<std::shared_ptr<Playlist>> seen;
		for (auto const& entry:entries) {
			require (entry.is_object () && entry.contains ("id") && entry["id"].is_string (),"invalid_track");
			std::shared_ptr<Track> t;
			for (auto const& item:*tracks)
				if (entry["id"]==item->id ().to_s ()) t=std::dynamic_pointer_cast<Track> (item);
			require (t && t->playlist () && seen.insert (t->playlist ()).second,"protected_track");
			if (entry.contains ("midi") && entry["midi"]==true) {
				require (!midi_writer && !holding_keys (),"release_keys");
				midi_writer=std::dynamic_pointer_cast<MidiTrack> (t);
				require (midi_eligible (midi_writer),"protected_track");
				require (t->input ()->ports ()->port (DataType::MIDI,0)->connected (),"no_input");
				take_lanes.emplace_back (t);
				continue;
			}
			require (capture_eligible (std::dynamic_pointer_cast<AudioTrack> (t)),"protected_track");
			auto n=t->n_inputs ().n_audio ();
			require (entry.contains ("ports") && entry["ports"].is_array () &&
			         entry["ports"].size ()==n && channels+n<=8,"input_conflict");
			channels+=n;
			take_lanes.emplace_back (t);
			auto& lane=take_lanes.back ();
			for (auto const& p:entry["ports"]) {
				require (p.is_string () && !p.get_ref<std::string const&> ().empty () &&
				         (!session.engine ().port_is_mine (p.get<std::string> ()) ||
				          io_record_source (t,lane.ports.size (),p.get<std::string> ())),"invalid_port");
				lane.ports.push_back (p.get<std::string> ());
			}
			if (!patched && !batch && !t->input ()->audio (0)->connected ()) {
				require (!(lane.monitor&MonitorInput),"input_conflict");
				temporary_input=true;
			} else require (lane.wired (),"input_conflict");
		}
	}

	bool release_take_inputs (bool added_click, bool stop_at_end) {
		lap_signal.disconnect ();
		{
			PBD::Mutex::Lock lock (session.engine ().process_lock ());
			for (auto& lane:take_lanes)
				if (auto writer=lane.writer.lock ()) writer->set_capture_previews ({});
		}
		traces.clear ();
		session.disable_record (false, true);
		for (auto& lane:take_lanes)
			session.set_control (lane.track->rec_enable_control (),0,PBD::Controllable::NoGroup);
		owner.await ([&] { return !armed (); }, "record disarm timeout");
		// A refused disconnect must not interrupt rollback. In particular
		// capture must never stay armed for a subsequent Stop to commit.
		auto disconnect = [] (auto const& io, auto const& port, std::string const& peer) {
			for (int attempt = 0; attempt < 2; ++attempt) {
				if (!port->connected_to (peer) || io->disconnect (port, peer) == 0) return true;
			}
			return !port->connected_to (peer);
		};
		bool restored = true;
		if (temporary_input) {
			auto io=capture->input ();
			restored = disconnect (io, io->audio (0), source);
		}
		for (auto& lane:take_lanes) {
			auto monitor=lane.track->monitoring_control ();
			if (track_take && monitor->monitoring_choice ()!=lane.monitor)
				session.set_control (monitor,lane.monitor,PBD::Controllable::NoGroup);
			lane.track->set_meter_point (track_take ? lane.meter : MeterPostFader);
		}
		if (added_click) {
			auto click = session.click_io ();
			for (auto const& sink : output) {
				if (!disconnect (click, click->nth (0), sink)) restored = false;
			}
		}
		Config->set_stop_at_session_end (stop_at_end);
		await_graph ();
		for (auto const& lane : take_lanes) {
			if (track_take && lane.track->monitoring_control ()->monitoring_choice () != lane.monitor) restored = false;
		}
		return restored;
	}

	void release_take_target () {
		if (!track_take && take_lanes.front ().layers.empty ()) {
			auto rows=std::make_shared<RouteList> ();
			rows->push_back (capture);
			session.remove_routes (rows);
			tracks=session.get_tracks ();
		}
		capture.reset ();
		native_audio.recording.store (false);
		midi_writer.reset ();
	}

	// This rollback is only valid before libardour starts rolling. Never
	// save or trim a playlist, discard a partial take or clear another
	// process's journal to turn a failed preflight into a normal Stop.
	[[noreturn]] void reject_take_start (NewTakePreflight& fresh, bool was_clean, bool added_click, bool stop_at_end, const char* error) {
		if (!stopped () || session.get_record_enabled ()) {
			throw std::runtime_error ("transport changed during record preflight");
		}
		bool const inputs_restored = release_take_inputs (added_click, stop_at_end);
		release_take_target ();
		take_lanes.clear ();
		if (!fresh.ready ()) await_graph ();
		bool const cleaned = fresh.retire ();
		bool const restored = inputs_restored && cleaned;
		if (restored && was_clean) session.set_clean ();
		if (take_journal.pin >= 0) require (take_journal.retire (journal ()), "recovery_required");
		require (restored, "record_restore_failed");
		auto pending = file.path ();
		require (!fs::exists (pending.replace_extension (".pending")), "recovery_required");
		throw Rejected {error};
	}

	void start_take (std::string const& input, std::string const& destination, bool loops, std::string const& lead) {
		require (!capture && stopped () && !armed (), "stop_first");
		bool const replace=session.config.get_record_mode ()==RecNonLayered;
		require (!replace || (input==midi_take && !loops),"midi_replace_only");
		select_writers (input,destination);
		auto range = session.locations ()->session_range_location ();
		require (range && !range->locked () && session.transport_sample () >= session.current_start_sample (), "session_range_required");
		// In punch mode the transport may run with a fully armed disk writer
		// before or after actual capture. DiskWriter::check_record_status
		// applies both boundaries in its own latency-compensated time domain.
		auto marker = session.locations ()->auto_punch_location ();
		bool in = session.config.get_punch_in (), out = session.config.get_punch_out ();
		require (!(in || out) || (marker && marker->end_sample () > marker->start_sample ()), "punch_required");
		require (lead.empty () || (!loops && !in && !out && !session.get_play_loop () && !session.get_play_range ()), "punch_enabled");
		counting=lead=="count" || session.config.get_count_in ();
		require (!counting || (lead.empty () || lead=="count"),"count_conflict");
		record_lead=lead.empty () || counting ? 0 : lead_length (lead,session.transport_sample ());
		auto cycle = session.locations ()->auto_loop_location ();
		if (loops) {
			require (!in && !out && session.loop_is_possible (), "punch_enabled");
			require (cycle && cycle->start_sample () >= session.current_start_sample () &&
			         cycle->end_sample () <= session.current_end_sample () &&
			         cycle->end_sample () - cycle->start_sample () > std::max<samplepos_t> (correction, session.get_block_size ()), "loop_required");
		}
		auto start = loops ? cycle->start_sample () : in ? marker->start_sample () : session.transport_sample ();
		require ((loops || start >= session.transport_sample ()) && (!in || start < session.current_end_sample ())
		         && (!out || marker->end_sample () > start + correction), "punch_position");
		require (!fs::exists (journal ()), "recovery_required");
		if (replace) {
			require (midi_writer && take_lanes.size ()==1,"midi_replace_only");
			take_lanes.front ().replacement=std::make_shared<MidiReplacement> (midi_writer,start,out ? marker->end_sample () : 0);
		}
		bool const was_clean = !session.dirty ();
		take_write_errors = session.capture_write_errors ();
		file.validate (session);
		attach_master ();
		NewTakePreflight fresh (session);
		bool const added_click = counting && session.click_io () && !session.click_io ()->connected ();
		if (counting) connect_click ();
		if (track_take) {
			capture=take_lanes.front ().track;
			if (temporary_input && take_lanes.front ().monitor!=MonitorDisk) {
				auto monitor=capture->monitoring_control ();
				session.set_control (monitor, MonitorDisk, PBD::Controllable::NoGroup);
				owner.await ([&] { return monitor->monitoring_choice () == MonitorDisk; }, "monitor disk timeout");
			}
		} else {
			await_track_cycle ();
			fresh.begin ();
			auto added = session.new_audio_track (1, 2, nullptr, 1, "Take", PresentationInfo::max_order, Normal, false);
			if (added.size () != 1) throw std::runtime_error ("cannot create track");
			fresh.remember (added.front ());
			capture = added.front ();
			tracks = session.get_tracks ();
			connect_disk_track (added.front ());
			take_lanes.emplace_back (capture);
		}
		traces.clear ();
		for (auto& lane:take_lanes) {
			if (!lane.midi ()) attach_trace (lane);
			lane.track->set_meter_point (MeterInput);
		}
		loop_capture = loops;
		if (loops) {
			laps->store (0,std::memory_order_relaxed);
			session.TransportLooped.connect_same_thread (lap_signal, [counter=laps] {
				counter->fetch_add (1,std::memory_order_relaxed);
			});
		}
		punch = start;
		source = input;
		auto io = capture->input ();
		if (temporary_input && io->connect (io->audio (0), source)) throw std::runtime_error ("cannot connect source");
		owner.await ([&] { return capture_inputs_ready (); }, "capture connection timeout");
		if (!session.wait_for_auto_connect ()) throw std::runtime_error ("auto connect timeout");
		await_graph ();
		for (auto const& lane:take_lanes)
			session.set_control (lane.track->rec_enable_control (),1,PBD::Controllable::NoGroup);
		owner.await ([&] {
			for (auto const& lane:take_lanes)
				if (!lane.track->rec_enable_control ()->get_value ()) return false;
			return session.have_rec_enabled_track ();
		}, "record arm timeout");
		bool const stop_at_end = Config->get_stop_at_session_end ();
		if (!prepare_recovery ()) {
			reject_take_start (fresh, was_clean, added_click, stop_at_end, "record_journal_failed");
		}
		take_begin.read ();
		native_audio.recording.store (true);
		Config->set_stop_at_session_end (out);
		bool const armed_ok = counting ? session.try_count_in_record_with_pending () :
		                      record_lead ? session.try_preroll_record_trim_with_pending (start, record_lead) :
		                      session.try_enable_record_with_pending ();
		if (!armed_ok) {
			reject_take_start (fresh, was_clean, added_click, stop_at_end, "record_checkpoint_failed");
		}
		if (counting || record_lead) {
			// Lead-in requests already scheduled transport after the checkpoint.
			owner.await ([&] { return session.actively_recording () && session.transport_state_rolling (); }, "lead start timeout");
			return;
		}
		// Allow the armed writer to observe the new status at rest before
		// the first rolling block.
		await_graph ();
		if (loops) session.request_play_loop (true, true);
		else session.request_roll ();
		owner.await ([&] {
			return session.actively_recording () || ((in || out) && session.transport_rolling ());
		}, "record roll timeout");
	}

	// Return errors after committing healthy tracks so the peer advances
	// its revision even when recovery metadata or a connection was lost.
	const char* finish_take (bool discard = false) {
		// The driver already supplied its own latency. Only a measured residual
		// is compensated here. Capture the tail before shortening the region.
		const auto requested = session.transport_sample ();
		const bool early = discard || (record_lead && requested<=punch) || (counting && !session.transport_rolling ());
		if (!early && correction && !loop_capture && session.actively_recording ()) {
			owner.await ([&] { return !session.actively_recording () ||
			                          session.transport_sample () >= requested + correction; });
		}
		if (early && !stopped ()) {
			session.request_stop (true);
			owner.await ([&] { return stopped () && !session.butler ()->transport_work_requested (); });
		} else stop ();
		// The transport can stand still while the butler is still flushing.
		// Never disarm or inspect the playlist before the writer has finished.
		owner.await ([&] { return stopped () && !session.butler ()->transport_work_requested (); }, "take flush timeout");
		bool const write_failed = session.capture_write_errors () != take_write_errors;
		take_end.read ();
		bool const restored = release_take_inputs (false, true);
		samplepos_t end=0;
		bool const cancelled=early || (session.config.get_punch_in () && requested<=punch);
		for (auto& lane:take_lanes) {
			require (lane.track->meter_point ()==(track_take ? lane.meter : MeterPostFader),"meter_point");

			if (lane.replacement) {
				lane.replacement->finish (lane.layers,cancelled || write_failed);
			} else {
				auto list=lane.playlist->region_list ();
				for (auto const& item:*list) if (!lane.before.erase (item->id ().to_s ())) lane.layers.push_back (item);
				require (lane.before.empty () && (loop_capture || lane.layers.size ()<=1),"unexpected_capture");
			}
			if (lane.layers.empty ()) {
				require (lane.midi () || cancelled || write_failed,"no_samples");
				continue;
			}
			// A MIDI track with no events may have no layers. Audio sources
			// on different tracks may have different latency-compensated tails.
			auto& takes=lane.layers;
			std::sort (takes.begin (),takes.end (),[](auto const& a,auto const& b){return a->start_sample ()<b->start_sample ();});
			for (auto const& region:takes) {
				auto original=region->position ();
				auto offset=region->start_sample ();
				if (!lane.midi () && correction && region->length_samples ()>correction) {
					if (region==takes.back ()) {
						region->trim_front (timepos_t (region->position_sample () + correction));
						region->set_position (original);
					} else {
						region->set_start (timepos_t (offset + correction));
					}
					require (region->position ()==original && region->start_sample ()==offset+correction,"capture_offset");
				}
				if (!lane.midi ()) {
					auto audio=std::dynamic_pointer_cast<AudioRegion> (region);
					require (audio && audio->n_channels ()==lane.track->n_inputs ().n_audio (),"missing_capture_channel");
					for (uint32_t ch=0;ch<audio->n_channels ();++ch)
						require (audio->source_length (ch).samples ()>=audio->start_sample ()+audio->length_samples (),"short_capture_channel");
				}
				end=std::max (end,region->position_sample ()+region->length_samples ());
			}
		}
		release_take_target ();
		if (end>0) extend_range (session.locations ()->session_range_location (),end);
		file.save (session,true);
		if (track_take && !write_failed) propose_take ();
		take_lanes.clear ();
		if (write_failed) {
			// The file save above preserves independent, healthy tracks. Keep a
			// unique inventory for manual salvage of partial source channels.
			// If making the archive fails, the original crash journal stays put.
			auto pattern = (journal ().parent_path () / "failed-take-XXXXXX").string ();
			if (!mkdtemp (pattern.data ())) throw std::runtime_error ("cannot archive failed take");
			if (!take_journal.retire (journal (), fs::path (pattern) / "capture.json")) return "recovery_required";
			return "capture_write_failed";
		}
		if (!take_journal.retire (journal ())) return "recovery_required";
		return restored ? nullptr : "record_restore_failed";
	}
