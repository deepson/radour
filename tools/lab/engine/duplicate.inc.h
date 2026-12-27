// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-01. Use the same Session factory as DuplicateRouteDialog::on_response.
// Reference https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/duplicate_routes_dialog.cc#L145-L203
// Keep generated IDs and controls alive across undo. Never reconnect devices.
struct RouteCopy {
    Strip route;
    ChanCount inputs, outputs;
    std::shared_ptr<Playlist> playlist;
    std::set<std::string> regions;
    struct Link {
        Strip other;
        DataType type;
        uint32_t here, there;
        bool input;
    };
    std::vector<Link> links;
    struct SendState {
        Strip dest;
        std::string id;
        std::shared_ptr<XMLNode> xml;
        int index;
    };
    std::vector<SendState> sends;
    std::set<std::string> region_ids () const {
        std::set<std::string> ids;
        if (playlist) {
            auto list=playlist->region_list ();
            for (auto const& item:*list) ids.insert (item->id ().to_s ());
        }
        return ids;
    }
    bool check_connections () const {
        size_t count=0;
        for (auto const& io:{route->input (),route->output ()}) {
            for (auto const& p:*io->ports ()) {
                std::vector<std::string> connections;
                p->get_connections (connections);
                count+=connections.size ();
            }
        }
        if (count!=links.size ()) return false;
        for (auto const& l:links) {
            auto p=(l.input ? route->input () : route->output ())->ports ()->port (l.type,l.here);
            auto q=(l.input ? l.other->output () : l.other->input ())->ports ()->port (l.type,l.there);
            if (!p || !q || !p->connected_to (q.get ())) return false;
        }
        return true;
    }
    void patch () {
        for (auto const& l:links) {
            auto io=l.input ? route->input () : route->output ();
            auto p=io->ports ()->port (l.type,l.here);
            auto q=(l.input ? l.other->output () : l.other->input ())->ports ()->port (l.type,l.there);
            require (p && q && (p->connected_to (q.get ()) || !io->connect (p,q->name ())),"patch_failed");
        }
    }
};

// EDIT-01. The same history entry owns a reversible creation or deletion.
// Store the route itself, not just its template: a later redo may still hold
// controls on the original instance. Removal retains the old playlist as
// unused, matching the native editor after save.
void change_routes (Json const& a,uint64_t& revision) {
    bool const removing=a["op"]=="console.remove_tracks";
    require (requested_scene<0 && !capture && stopped () && !armed (),"stop_first");
    require (a.contains ("tracks") && a["tracks"].is_array () && !a["tracks"].empty () &&
             a["tracks"].size ()<=16);
    if (!removing) require (a.contains ("count") && a["count"].is_number_unsigned () &&
             a["count"]>=1 && a["count"]<=16 && a.contains ("playlist") &&
             (a["playlist"]=="copy" || a["playlist"]=="new") && a.contains ("at") &&
             (a["at"]=="first" || a["at"]=="before" || a["at"]=="after" || a["at"]=="last"));
    auto const n=removing ? 1u : a["count"].get<uint32_t> ();
    auto all=session.get_routes ();
    if (!removing) require (n*a["tracks"].size ()<=16 && all->size ()+n*a["tracks"].size ()<=256,"strip_limit");
    std::set<std::string> ids;
    for (auto const& id:a["tracks"]) require (id.is_string () && ids.insert (id.get<std::string> ()).second,"unknown_route");
    std::vector<Strip> sources;
    std::vector<std::pair<Strip,PresentationInfo::order_t>> old;
    size_t audio=0;
    bool copy=!removing && a["playlist"]=="copy";
    for (auto const& r:*all) {
        old.emplace_back (r,r->presentation_info ().order ());
        bool selected=ids.count (r->id ().to_s ());
        if (auto t=std::dynamic_pointer_cast<AudioTrack> (r))
            if (t->playlist ()) audio+=t->playlist ()->n_regions ()*(1+(copy && selected ? n : 0));
        if (!selected) continue;
        require (cue_sends (r).empty () && r->can_solo () && !r->is_master () && !r->is_monitor () && !r->is_auditioner () &&
                 r->gain_control () && !r->route_group () && !r->gain_control ()->slaved (),"duplicate_unavailable");
        if (auto t=std::dynamic_pointer_cast<Track> (r)) {
            require (t->freeze_state ()!=Track::Frozen && t->playlist () && !t->playlist ()->shared () &&
                     !t->playlist ()->frozen (),"protected_track");
        }
        if (!session.io_plugs ()->empty ()) for (bool input:{true,false}) {
            auto width=(input ? r->n_inputs () : r->n_outputs ()).n_audio ();
            for (uint32_t i=0;i<width;++i) require (!io_point (r,input,i),"io_fx_connected");
        }
        for (auto const& p:visible_chain (r)) {
            auto fx=std::dynamic_pointer_cast<PluginInsert> (p);
            // The route template would reference another insert's bank.
            require (removing || !is_fluid (fx),"soundfont_duplicate");
            require (!std::dynamic_pointer_cast<PortInsert> (p),"insert_protected");
            require ((!std::dynamic_pointer_cast<Send> (p) || aux (p)) && (!fx || !fx->has_sidechain ()),"duplicate_sidechain");
        }
        sources.push_back (r);
    }
    require (ids.size ()==sources.size (),"unknown_route");
    require (audio<=16384,"region_limit");
    if (copy && std::any_of (sources.begin (),sources.end (),[] (Strip const& r) {return bool (std::dynamic_pointer_cast<MidiTrack> (r));})) {
        auto m=music ();
        size_t clips=0, events=0;
        for (auto const& c:m.at ("clips")) {
            auto mult=1+(ids.count (c.at ("track").get<std::string> ()) ? n : 0);
            clips+=mult;
            events+=mult*(c.at ("notes").size ()+c.at ("cc").size ());
        }
        require (clips<=4096 && events<50000,"music_limit");
    }
    std::sort (sources.begin (),sources.end (),[] (Strip const& l,Strip const& r){return l->presentation_info ().order ()<r->presentation_info ().order ();});
    auto index=PresentationInfo::max_order;
    if (!removing) {
        if (a["at"]=="first") index=0;
        else if (a["at"]=="before") index=sources.front ()->presentation_info ().order ();
        else if (a["at"]=="after") index=sources.back ()->presentation_info ().order ()+1;
    }
    auto routes=std::make_shared<RouteList> ();
    auto copies=std::make_shared<std::vector<RouteCopy>> ();
    auto plan=std::make_shared<std::vector<std::vector<RouteCopy::Link>>> ();
    for (auto const& r:sources) {
        plan->emplace_back ();
        for (auto const& other:*all) {
            if (r==other || other->is_monitor () || other->is_auditioner ()) continue;
            for (auto type:{DataType::AUDIO,DataType::MIDI}) for (bool input:{false,true}) {
                auto p=input ? r->input () : r->output ();
                auto q=input ? other->output () : other->input ();
                for (uint32_t i=0;i<p->n_ports ().get (type);++i) for (uint32_t j=0;j<q->n_ports ().get (type);++j) {
                    if (p->ports ()->port (type,i)->connected_to (q->ports ()->port (type,j).get ()))
                        plan->back ().push_back ({other,type,i,j,input});
                }
            }
        }
    }

    if (removing) {
        for (size_t i=0;i<sources.size ();++i) {
            auto r=sources[i];
            auto t=std::dynamic_pointer_cast<Track> (r);
            RouteCopy c{r,r->n_inputs (),r->n_outputs (),t ? t->playlist () : nullptr,{},plan->at (i),{}};
            c.regions=c.region_ids ();
            require (c.check_connections (),"route_devices");
            routes->push_back (r);
            copies->push_back (std::move (c));
        }
    }
    // Incoming AUX sends live on surviving strips. Preserve their exact
    // positions before Session::remove_routes automatically discards them.
    using Returns=std::vector<std::pair<Strip,RouteCopy::SendState>>;
    auto incoming=std::make_shared<Returns> ();
    edit ({[=] (double forward) {
        require (requested_scene<0 && !capture && stopped () && !armed (),"stop_first");
        await_track_cycle ();
        auto provision=[&] (bool attach) {
            PBD::Mutex::Lock lock (session.engine ().process_lock ());
            for (auto const& c:*copies) {
                if (c.route->input ()->ensure_io (attach ? c.inputs : ChanCount (),false) ||
                    c.route->output ()->ensure_io (attach ? c.outputs : ChanCount (),false))
                    throw std::runtime_error ("cannot restore duplicate channel ports");
            }
        };
        auto detach=[&] {
            // Snapshot AUX state at undo, not creation: older history entries
            // may have recreated individual processors in the meantime.
            for (auto& c:*copies) {
                c.sends.clear ();
                int index=0;
                for (auto const& p:visible_chain (c.route)) {
                    if (auto s=aux (p)) {
                        c.sends.push_back ({s->target_route (),s->id ().to_s (),std::shared_ptr<XMLNode> (&s->get_state ()),index});
                        require (!c.route->remove_processor (s),"remove_failed");
                    }
                    ++index;
                }
            }
            if (removing) {
                incoming->clear ();
                for (auto const& item:old) {
                    auto source=item.first;
                    if (ids.count (source->id ().to_s ())) continue;
                    int position=0;
                    for (auto const& p:visible_chain (source)) {
                        if (auto s=aux (p)) {
                            auto dest=s->target_route ();
                            if (ids.count (dest->id ().to_s ()))
                                incoming->emplace_back (source,RouteCopy::SendState{dest,s->id ().to_s (),std::shared_ptr<XMLNode> (&s->get_state ()),position});
                        }
                        ++position;
                    }
                }
            }
            session.remove_routes (routes);
            provision (false);
            for (auto const& c:*copies) if (c.playlist) {
                // A history entry still owns the live Track, so its native
                // references survive. Retire only the session index for save.
                c.playlist->InUse (false);
                if (!removing) session.playlists ()->suspend_unused (c.playlist);
            }
            PresentationInfo::ChangeSuspender batch;
            if (!removing) for (auto const& item:old) item.first->set_presentation_order (item.second);
            tracks=session.get_tracks ();
        };
        if (!forward) {
            for (auto const& c:*copies) {
                auto t=std::dynamic_pointer_cast<Track> (c.route);
                auto isolate=c.route->solo_isolate_control ();
                require (!c.route->self_soloed () && (!isolate || !isolate->self_solo_isolated ()),"route_solo");
                require (!std::any_of (rta.begin (),rta.end (),[&] (RtaTap const& tap) {return tap.id==c.route->id ().to_s ();}),"active_tap");
                require (!t || (t->playlist ()==c.playlist && c.region_ids ()==c.regions),"protected_track");
                require (c.check_connections (),"connected_route");
            }
            detach ();
        } else {
            bool initial=routes->empty ();
            if (initial) {
                try {
                    for (size_t i=0;i<sources.size ();++i) {
                        auto const& src=sources[i];
                        std::unique_ptr<XMLNode> state (&src->get_state ());
                        state->remove_nodes_and_delete ("Slavable");
                        state->remove_node_and_delete ("Controllable","name","rec-enable");
                        for (auto io:state->children ("IO")) {
                            io->remove_nodes_and_delete ("Bundle");
                            for (auto port:io->children ("Port")) port->remove_nodes_and_delete ("Connection");
                        }
                        auto order=index==PresentationInfo::max_order ? index : index+routes->size ();
                        bool const native_copy=copy && bool (std::dynamic_pointer_cast<MidiTrack> (src));
                        auto made=session.new_route_from_template (n,order,*state,"",native_copy ? CopyPlaylist : NewPlaylist);
                        for (auto const& route:made) {
                            routes->push_back (route);
                            auto t=std::dynamic_pointer_cast<Track> (route);
                            RouteCopy c{route,src->n_inputs (),src->n_outputs (),t ? t->playlist () : nullptr,{},plan->at (i),{}};
                            c.regions=c.region_ids ();
                            copies->push_back (std::move (c));
                        }
                        require (made.size ()==n,"cannot_create_route");
                    }
                } catch (...) {
                    if (!routes->empty ()) detach ();
                    throw;
                }
            } else {
                for (auto const& c:*copies) require (session.io_name_is_legal (c.route->name ()),"name_in_use");
                provision (true);
                for (auto const& c:*copies) {
                    c.route->solo_control ()->set_flag (PBD::Controllable::RealTime);
                    if (c.playlist) c.playlist->InUse (true);
                    auto& pi=c.route->presentation_info ();
                    pi.set_flags (PresentationInfo::Flag (pi.flags () & ~PresentationInfo::OrderSet));
                }
                session.add_routes (*routes,false,false,index);
                if (removing) {
                    PresentationInfo::ChangeSuspender batch;
                    for (auto const& item:old) item.first->set_presentation_order (item.second);
                }
            }
            try {
                for (size_t i=0;i<copies->size ();++i) {
                    auto& c=copies->at (i);
                    auto audio=std::dynamic_pointer_cast<AudioTrack> (sources[i/n]);
                    if (initial && copy && audio) {
                        // Playlist's subregion copy can append a knot at length,
                        // even when the original ends at length - 1. Preserve
                        // the native names and independent IDs, but copy the
                        // exact curve and plugin lines before adding the region.
                        auto list=audio->playlist ()->region_list ();
                        std::vector<std::pair<std::shared_ptr<AudioRegion>,uint64_t>> cloned;
                        for (auto const& item:*list) {
                            auto r=std::dynamic_pointer_cast<AudioRegion> (item);
                            require (bool (r),"invalid_region");
                            auto fresh=std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (item,true,true));
                            require (bool (fresh),"invalid_region");
                            Evoral::ControlList events (*r->envelope ());
                            fresh->envelope ()->copy_events (events);
                            copy_region_lines (r,fresh,0,r->length_samples ());
                            cloned.emplace_back (fresh,r->layering_index ());
                        }
                        auto& pl=c.playlist;
                        pl->set_name (c.route->name ()+".1");
                        pl->freeze ();
                        for (auto const& p:cloned) pl->add_region (p.first,p.first->position ());
                        for (auto const& p:cloned) p.first->set_layering_index (p.second);
                        pl->thaw ();
                        c.regions=c.region_ids ();
                    }
                    require (c.route->n_inputs ()==c.inputs && c.route->n_outputs ()==c.outputs,"invalid_port");
                    for (auto const& s:c.sends) restore_aux (c.route,s.dest,s.id,*s.xml,s.index);
                    c.patch ();
                }
                for (auto const& entry:*incoming) {
                    auto const& s=entry.second;
                    restore_aux (entry.first,s.dest,s.id,*s.xml,s.index);
                }
                owner.await ([&] {
                    return std::all_of (copies->begin (),copies->end (),[] (RouteCopy const& c) { return c.check_connections (); });
                },"duplicate connection timeout");
            } catch (...) { detach (); throw; }
        }
        tracks=session.get_tracks ();
        await_graph ();
        session.set_dirty ();
    },double (removing),double (!removing)},revision);
}
