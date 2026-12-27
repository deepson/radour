// SPDX-License-Identifier: GPL-3.0-or-later

// INST-01. The strip stays in place. Never drop a patched output or
// reconfigure a downstream hand-wired insert under a different channel count.
void change_instrument (Strip const& r, Insert const& fx, Json const& a, uint64_t& revision) {
    require (graph_editable () && stopped () && !capture && requested_scene<0,"stop_first");
    require (std::dynamic_pointer_cast<MidiTrack> (r) && r->the_instrument ()==fx &&
             !r->strict_io () && !fx->has_sidechain () && fx->get_count ()==1,"instrument_wiring");
    bool fluid=a["op"]=="console.soundfont";
    bool octet=!fluid && a.contains ("instrument") && a["instrument"]=="octet";
    uint32_t width=octet ? 16 : 2;
    if (fluid) require (has_fluid () && a.contains ("file") && a["file"].is_string (), "invalid_soundfont");
    else require ((octet || (a.contains ("instrument") && a["instrument"]=="reasonable")) &&
                  a.contains ("outputs") && a["outputs"].is_number_unsigned () &&
                  a["outputs"]==width,"incompatible_pins");
    std::string const drum="urn:dawlab:octet", synth="https://community.ardour.org/node/7596";
    auto from=fx->plugin ()->unique_id ();
    auto to=fluid ? std::string (fluid_uri) : octet ? drum : synth;
    require ((fluid ? (from==synth || from==fluid_uri) : octet ? from==synth : from==drum || from==fluid_uri) &&
             r->n_outputs ().n_audio ()==(from==drum ? 16u : 2u) &&
             fx->output_streams ()==r->n_outputs (),"instrument_wiring");
    if (fluid || from==fluid_uri) require (!fx->custom_cfg () && !holding_keys (), "instrument_wiring");
    auto plug=find_plugin (session,to,LV2);
    require (plug && plug->unique_id ()==to,"missing_plugin");
    auto fresh=std::make_shared<PluginInsert> (session,*r,plug);
    auto id=fx->id ().to_s (), next=fresh->id ().to_s ();
    auto bank=fluid ? a["file"].get<std::string> () : std::string ();
    if (fluid) {
        require (sf2_name (bank), "invalid_soundfont");
        fresh->extra_xml (fluid_name,true)->set_property ("name",bank);
    }
    auto original=r->n_outputs ();
    auto bypass=r->panner_shell ()->bypassed ();
    edit ({[this,r,id,next,original,width,octet,bypass,bank,fresh,restore_missing=false,restore=std::shared_ptr<XMLNode> ()](double forward) mutable {
        require (graph_editable () && stopped () && !capture && requested_scene<0,"stop_first");
        auto old=pin_target (r,forward ? id : next);
        require (old==r->the_instrument () && !old->has_sidechain (),"instrument_wiring");
        uint32_t desired=forward ? width : original.n_audio ();
        for (auto c=desired;c<r->n_outputs ().n_audio ();++c)
            require (!r->output ()->audio (c)->connected (),"instrument_wiring");
        bool after=false;
        for (auto const& p:visible_chain (r)) {
            if (p==old) { after=true; continue; }
            if (!after || p==r->amp () || p==r->peak_meter ()) continue;
            auto fx=std::dynamic_pointer_cast<PluginInsert> (p);
            require (fx && fx->plugin () && fx->plugin ()->unique_id ()=="urn:ardour:a-comp" &&
                     !fx->custom_cfg () && !fx->has_sidechain () && fx->thru_map ().n_total ()==0 &&
                     fx->get_count ()==r->n_outputs ().n_audio (),"instrument_wiring");
            for (uint32_t n=0;n<fx->get_count ();++n) {
                bool in=false, out=false;
                require (fx->input_map (n).get (DataType::AUDIO,0,&in)==n && in &&
                         fx->output_map (n).get (DataType::AUDIO,0,&out)==n && out,"instrument_wiring");
            }
        }
        auto recreate=[&](XMLNode const& state) {
            auto sub=std::make_shared<PluginInsert> (session,*r);
            sub->set_owner (r.get ());
            require (!sub->set_state (state,PBD::Stateful::current_state_version),"plugin_state");
            sub->set_owner (nullptr);
            return sub;
        };
        auto const missing=missing_sf2 (session,old);
        if (!fresh && !restore_missing && attr (*restore,"unique-id")==fluid_uri)
            require (sf2_header (fs::path (session.plugins_dir ()) / (forward ? next : id) / "state1" / "Bank.sf2"),"soundfont_missing");
        StagedBank staged;
        auto sub=fresh ? fresh : recreate (*restore);
        if (fresh && !bank.empty ()) stage_sf2 (staged,file.path ().parent_path (),next,bank);
        require (sub->id ().to_s ()==(forward ? next : id),"plugin_state");
        auto before=r->n_outputs ();
        auto saved=std::shared_ptr<XMLNode> (&old->get_state ());
        auto resize=[&](ChanCount const& ports) {
            if (r->n_outputs ()==ports) return;
            PBD::Mutex::Lock lock (session.engine ().process_lock ());
            require (!r->output ()->ensure_io (ports,false),"incompatible_pins");
        };
        require (!r->replace_processor (old,sub),"incompatible_pins");
        try {
            auto ports=original;
            ports.set_audio (desired);
            require (sub->output_streams ()==ports,"incompatible_pins");
            resize (ports);
            if (is_fluid (sub) && !restore_missing)
                await_sf2 (owner,session,sub,!!fresh);
        } catch (...) {
            auto prev=recreate (*saved);
            require (!r->replace_processor (sub,prev),"plugin_state");
            resize (before);
            if (is_fluid (prev) && !missing_sf2 (session,prev)) await_sf2 (owner,session,prev,false);
            refresh_instruments ();
            await_graph ();
            throw;
        }
        staged.file.clear ();
        restore_missing=missing;
        r->panner_shell ()->set_bypassed (forward && width!=original.n_audio () ? octet : bypass);
        refresh_instruments ();
        fresh.reset ();
        restore=std::move (saved);
        await_graph ();
        session.set_dirty ();
    },0,1},revision);
}
// EDIT-01, IO-05. Session owns naming, presentation order, track playlists
// and processor construction. Only the command thread changes this graph.
bool valid_channel_name (std::string const& name) const {
    return !name.empty () && name.size () <= 128 && name.find_first_not_of (" ") != std::string::npos
        && name.find_first_of (":/\\") == std::string::npos
        && std::none_of (name.begin (), name.end (), [] (unsigned char c) { return c < 32; })
        && g_utf8_validate (name.c_str (), name.size (), nullptr);
}

// A permutation of existing presentation keys never inserts DSP nodes or
// repatches ports. Keep the master and non-route stripables in their slots.
void reorder_channels (Json const& a, uint64_t& revision) {
    require (a.contains ("tracks") && a["tracks"].is_array () && !a["tracks"].empty () && a["tracks"].size ()<=256 &&
             a.contains ("target") && a["target"].is_string () && a.contains ("mode") && a["mode"].is_string ());
    auto const target=a["target"].get<std::string> ();
    bool const up=a["mode"]=="up", down=a["mode"]=="down", before=a["mode"]=="before", after=a["mode"]=="after";
    require ((target.empty () && (up || down)) || (!target.empty () && (before || after)));
    std::set<std::string> ids;
    for (auto const& j : a["tracks"]) require (j.is_string () && ids.insert (j.get<std::string> ()).second);
    require (!ids.count (target), "invalid_target");
    std::map<PresentationInfo::order_t,Strip> ordered;
    auto all=session.get_routes ();
    for (auto const& r : *all) {
        if (r->is_master () || r->is_monitor () || r->is_auditioner () || !r->gain_control ()) continue;
        require (ordered.emplace (r->presentation_info ().order (),r).second, "ambiguous_order");
    }
    auto selected = [&ids] (Strip const& r) { return ids.count (r->id ().to_s ()); };
    std::vector<PresentationInfo::order_t> keys;
    std::vector<Strip> old, moved, rows;
    for (auto const& item : ordered) {
        old.push_back (item.second);
        keys.push_back (item.first);
        if (selected (item.second)) moved.push_back (item.second);
        else rows.push_back (item.second);
    }
    require (moved.size () == ids.size (), "unknown_route");
    if (up || down) {
        rows=old;
        if (down) std::reverse (rows.begin (),rows.end ());
        if (selected (rows.front ())) return;
        for (size_t i=1;i<rows.size ();++i) if (selected (rows[i])) std::swap (rows[i-1],rows[i]);
        if (down) std::reverse (rows.begin (),rows.end ());
    } else {
        auto it=std::find_if (rows.begin (),rows.end (),[&] (Strip const& r) {return target==r->id ().to_s ();});
        require (it!=rows.end (), "unknown_target");
        rows.insert (it+int (after),moved.begin (),moved.end ());
    }
    if (rows==old) return;
    edit ({[this,keys,old,rows] (double forward) {
        auto const& current = forward ? rows : old;
        PresentationInfo::ChangeSuspender batch;
        for (size_t i=0;i<keys.size ();++i) if (old[i]!=rows[i]) current[i]->set_presentation_order (keys[i]);
        session.set_dirty ();
    },0,1},revision);
}

Change plan_channels (Json const& a, std::shared_ptr<RouteList> rows, bool audio_import=false) {
    require (graph_editable () && (audio_import || stopped ()), "stop_first");
    require (a.contains ("kind") && (a["kind"] == "track" || a["kind"] == "bus" || a["kind"] == "midi" || a["kind"]=="midi_bus" || a["kind"]=="foldback")
        && a.contains ("channels") && a["channels"].is_number_unsigned () && a["channels"] >= 1 && a["channels"] <= 8
        && a.contains ("count") && a["count"].is_number_unsigned () && a["count"] >= 1 && a["count"] <= 16
        && a.contains ("name") && a["name"].is_string () && a.contains ("master") && a["master"].is_boolean ());
    auto name = a["name"].get<std::string> ();
    require (valid_channel_name (name), "invalid_name");
    auto count = a["count"].get<uint32_t> ();
    auto channels = a["channels"].get<int> ();
    // Delivery::can_support_io_configuration widens the output to match
    // all streams from the last processor. Like Session::auto_connect
    // (libs/ardour/session.cc), map outputs cyclically to the master pair.
    bool const foldback=a["kind"]=="foldback";
    require (!foldback || (channels<=2 && !a["master"].get<bool> () && a.contains ("at") && a["at"]=="last"),"invalid_bus");
    bool const bus=foldback || a["kind"]=="bus" || a["kind"]=="midi_bus";
    bool const midi=a["kind"]=="midi" || a["kind"]=="midi_bus";
    bool const device=a.contains ("op") && a["op"]=="device.create_pair";
    bool const positioned=a.contains ("op") && (a["op"]=="console.create_at" || (device && a.contains ("at")));
    Stereo targets;
    if (device) {
        require (live && !audio_import && !midi && !foldback && channels<=2 &&
                 !a["master"].get<bool> () && a.contains ("ports") && a["ports"].is_array () &&
                 a["ports"].size ()==2 && a["ports"][0].is_string () && a["ports"][1].is_string (),"invalid_port");
        targets=a["ports"].get<Stereo> ();
        auto available=pairs (physical (false));
        require (std::find (available.begin (),available.end (),targets)!=available.end (),"port_unavailable");
    }
    bool const octet=positioned && a.contains ("instrument") && a["instrument"]=="octet";
    require (!octet || a["kind"]=="midi","invalid_midi_port");
    bool const synth=positioned ? a.contains ("instrument") && (a["instrument"]=="reasonable" || octet) : midi;
    bool const bare=midi && !synth;
    require (!midi || channels==1,"invalid_midi_port");
    require (!bare || !a["master"].get<bool> (),"invalid_port");
    uint32_t const outputs=bare ? 0u : octet ? 16u : foldback ? channels : std::max (channels,2);
    auto order=PresentationInfo::max_order;
    std::vector<std::pair<Strip,PresentationInfo::order_t>> old;
    if (positioned) {
        require (a.contains ("instrument") && (a["instrument"]=="none" || (midi && synth)) &&
                 a.contains ("at") && a.contains ("target") && a["target"].is_string ());
        bool const relative=a["at"]=="before" || a["at"]=="after";
        require ((relative && a["target"]!="") || ((a["at"]=="first" || a["at"]=="last") && a["target"]==""));
        if (a["at"]=="first") order=0;
        auto all=session.get_routes ();
        for (auto const& r:*all) {
            if (r->is_monitor () || r->is_auditioner ()) continue;
            auto current=r->presentation_info ().order ();
            old.emplace_back (r,current);
            if (relative && r->id ().to_s ()==a["target"]) {
                require (current<PresentationInfo::max_order-1,"invalid_target");
                order=current + unsigned (a["at"]=="after");
            }
        }
        require (!relative || order!=PresentationInfo::max_order,"unknown_target");
    }
    // Preserve the negotiated MIDI output alongside the audio pair on
    // instrument strips. Pure MIDI routes have no audio ports to connect.
    auto widths=std::make_shared<std::vector<ChanCount>> ();
    auto positions=std::make_shared<decltype (old)> ();
    PluginInfoPtr instrument;
    if (synth) {
        std::string uri=octet ? "urn:dawlab:octet" : "https://community.ardour.org/node/7596";
        for (auto const& info : PluginManager::instance ().lv2_plugin_info ())
            if (info->unique_id == uri) instrument = info;
        require (bool (instrument), "missing_plugin");
    }
    bool connect = a["master"];
    auto master = session.master_out ();
    require (!connect || (master && master->n_inputs ().n_audio () >= 2), "missing_master");
    require (session.get_routes ()->size () + count <= 256, "strip_limit");

    return {[=] (double forward) {
        require (graph_editable () && (audio_import || stopped ()), "stop_first");
        await_track_cycle ();
        // Only the original local click authorizes device connections.
        // On redo the existing strips retain labels but stay disconnected.
        bool wire=device && rows->empty () && forward;
        auto provision = [&] (bool attach) {
            PBD::Mutex::Lock lock (session.engine ().process_lock ());
            auto in = attach ? ChanCount (midi ? DataType::MIDI : DataType::AUDIO, channels) : ChanCount ();
            size_t i=0;
            for (auto const& r : *rows) {
                auto out=attach ? widths->at (i++) : ChanCount ();
                if (r->input ()->ensure_io (in, false) || r->output ()->ensure_io (out, false))
                    throw std::runtime_error ("cannot restore channel ports");
            }
        };
        auto restore_order=[&] {
            PresentationInfo::ChangeSuspender suspended;
            for (auto const& item:old) item.first->set_presentation_order (item.second);
        };
        if (!forward) {
            // Do not discard a take or a connection established independently
            // of the edit history (e.g. a user patch in the running graph).
            for (auto const& r : *rows) {
                auto t = std::dynamic_pointer_cast<Track> (r);
                require (!t || (t->playlist () && t->playlist ()->empty ()), "nonempty_track");
                require (!r->input ()->connected (), "connected_route");
                for (uint32_t m=0;m<r->n_outputs ().n_midi ();++m)
                    require (!r->output ()->midi (m)->connected (),"connected_route");
                require (r->n_outputs ().n_audio ()==outputs,"connected_route");
                for (uint32_t c=0; c<outputs; ++c) {
                    auto p = r->output ()->audio (c);
                    std::vector<std::string> ports;
                    p->get_connections (ports);
                    require (connect ? ports.size ()==1 && p->connected_to (master->input ()->audio (c%2).get ())
                                     : ports.empty (), "connected_route");
                }
            }
            session.remove_routes (rows);
            provision (false);
            restore_order ();
        } else {
            // Session::new_audio_* normally follows the profile's auto-connect
            // policy. In this private engine, never patch external devices or
            // the master implicitly, even on a graph with physical ports.
            if (rows->empty ()) {
                struct Manual {
                    AutoConnectOption saved = Config->get_output_auto_connect ();
                    Manual () { Config->set_output_auto_connect (ManualConnect); }
                    ~Manual () { Config->set_output_auto_connect (saved); }
                } scoped;
                if (midi && bus) {
                    *rows=session.new_midi_route (nullptr,count,name,bare,instrument,nullptr,PresentationInfo::MidiBus,order);
                } else if (midi) {
                    auto created = session.new_midi_track (ChanCount (DataType::MIDI, 1),
                        bare ? ChanCount (DataType::MIDI,1) : ChanCount (DataType::AUDIO,outputs),
                        bare, instrument, nullptr, nullptr, count, name, order, Normal, false);
                    rows->assign (created.begin (), created.end ());
                    // Preserve the eight discrete pairs, even when the caller
                    // explicitly folds them down onto a stereo master.
                    if (octet) for (auto const& r:*rows) r->panner_shell ()->set_bypassed (true);
                } else if (bus) {
                    *rows = session.new_audio_route (channels, outputs, nullptr, count, name, foldback ? PresentationInfo::FoldbackBus : PresentationInfo::AudioBus, order);
                } else {
                    auto created = session.new_audio_track (channels, outputs, nullptr, count, name, order, Normal, false);
                    rows->assign (created.begin (), created.end ());
                }
                for (auto const& r:*rows) widths->push_back (r->n_outputs ());
                // add_routes retains existing presentation keys on redo.
                // Keep the whole sequence, including shifted original strips.
                if (positioned) {
                    for (auto const& item:old) positions->emplace_back (item.first,item.first->presentation_info ().order ());
                    for (auto const& r:*rows) positions->emplace_back (r,r->presentation_info ().order ());
                }
            } else {
                // All subsequent history entries refer to the same controls,
                // playlist and IDs, even across a remove / re-add.
                for (auto const& r : *rows) require (session.io_name_is_legal (r->name ()), "name_in_use");
                provision (true);
                // remove_routes clears the RT flag while resetting solo. The
                // normal live control must dispatch through the engine again.
                for (auto const& r : *rows) r->solo_control ()->set_flag (PBD::Controllable::RealTime);
                session.add_routes (*rows, false, false, order);
                PresentationInfo::ChangeSuspender suspended;
                for (auto const& item:*positions) item.first->set_presentation_order (item.second);
            }
            try {
                require (rows->size () == count, "cannot_create_route");
                for (auto const& r : *rows) {
                    if (!r->presentation_info ().color ()) {
                        static constexpr uint32_t palette[] = {0xaf655bff,0x829e85ff,0xcc9b5bff,0x88718cff,0x669799ff,0x986952ff,0xb87d86ff,0xa15050ff};
                        r->presentation_info ().set_color (palette[r->presentation_info ().order ()%8]);
                    }
                    require (r->n_outputs ().n_audio () == outputs && (midi ? r->n_inputs ().n_midi () == 1 && bool (r->the_instrument ())==synth
                            && (!bare || r->n_outputs ().n_midi ()==1)
                            : r->n_inputs ().n_audio () == uint32_t (channels)), "invalid_port");
                    if (wire) {
                        auto out=r->output ();
                        for (uint32_t c=0;c<2;++c) {
                            require (!out->audio (c)->connected () && !out->connect (out->audio (c),targets[c]),"patch_failed");
                            port_hint (*r->extra_xml (port_hints_node,true),false,false,c,targets[c],true);
                        }
                    }
                    if (connect) for (uint32_t c=0; c<outputs; ++c) {
                        auto out = r->output ();
                        auto dst = master->input ()->audio (c%2);
                        if (!out->audio (c)->connected_to (dst.get ()))
                            require (out->connect (out->audio (c), dst->name ()) == 0, "patch_failed");
                    }
                }
                owner.await ([&] {
                    for (auto const& r : *rows) for (uint32_t c=0; c<outputs; ++c) {
                        auto p = r->output ()->audio (c);
                        if (wire) {
                            if (!session.engine ().port_engine ().get_port_by_name (targets[c])) return true;
                            if (!p->connected_to (targets[c])) return false;
                        } else if (connect ? !p->connected_to (master->input ()->audio (c%2).get ()) : p->connected ()) return false;
                    }
                    return true;
                }, "channel connection timeout");
                if (wire) for (auto const& r:*rows) for (uint32_t c=0;c<2;++c)
                    require (r->output ()->audio (c)->connected_to (targets[c]),"port_unavailable");
            } catch (...) {
                if (!rows->empty ()) session.remove_routes (rows);
                restore_order ();
                tracks = session.get_tracks ();
                throw;
            }
        }
        tracks = session.get_tracks ();
        if (octet) refresh_instruments ();
        await_graph ();
        session.set_dirty ();
    },0,1};
}

void add_channels (Json const& a, uint64_t& revision) {
    edit (plan_channels (a, std::make_shared<RouteList> ()), revision);
}
