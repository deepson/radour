// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-02. Playlist selection is a Track change, not a second disk reader.
// Native reference: gtk2_ardour/route_ui.cc#L2641 and editor.cc#L3691
// https://github.com/Ardour/ardour/tree/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour
using TakeList = std::shared_ptr<Playlist>;

bool local_list (std::shared_ptr<Track> const& t, TakeList const& p) const {
    return p && t && p->data_type ()==t->data_type () && p->get_orig_track_id ()==t->id ()
        && !p->shared () && !p->hidden () && !p->frozen () && (!p->used () || t->playlist ()==p);
}

Json take_lists (std::shared_ptr<Track> const& t) const {
    auto result = Json::array ();
    if (!t || !t->playlist ()) return result;
    auto lists=session.playlists ()->playlists_for_track (t);
    std::sort (lists.begin (), lists.end (), [] (TakeList const& a, TakeList const& b) { return a->id () < b->id (); });
    bool writable=t->freeze_state ()!=Track::Frozen && t->id ().to_s ()!=film_route () && local_list (t,t->playlist ());
    for (auto const& p : lists) {
        if (p->data_type ()!=t->data_type () || p->hidden ()) continue;
        result.push_back ({{"id",p->id ().to_s ()},{"name",p->name ()},{"active",p==t->playlist ()},{"group",p->pgroup_id ()},
            {"writable",writable && local_list (t,p)},{"regions",p->n_regions ()}});
    }
    return result;
}

void ready_for_playlist (std::shared_ptr<Track> const& t) const {
    require (requested_scene < 0 && !capture && stopped () && !armed (), "stop_first");
    require (t && t->freeze_state () != Track::Frozen && t->id ().to_s ()!=film_route ()
        && local_list (t,t->playlist ()), "protected_track");
}

struct TakeSwitch {
    std::shared_ptr<Track> track;
    TakeList before,after;
};

void switch_playlists (std::vector<TakeSwitch> rows, std::string mode, std::string name, uint64_t& revision) {
    if (rows.empty ()) return;
    bool create=mode=="copy" || mode=="new";
    std::string stamp;
    if (create) {
        // GTK groups a batch by a timestamp. Commands from a control
        // surface may create two different groups within one second.
        auto base=Playlist::generate_pgroup_id ();
        stamp=base;
        std::set<std::string> used;
        std::vector<TakeList> all;
        session.playlists ()->get (all);
        for (auto const& p : all) used.insert (p->pgroup_id ());
        for (unsigned i=1; used.count (stamp); ++i) stamp=base+"."+std::to_string (i);
    }
    edit ({[this,rows=std::move (rows),create,mode,name,stamp] (double forward) mutable {
        if (forward && create) require (!session.playlists ()->by_name (name),"name_in_use");
        for (auto const& row : rows) {
            ready_for_playlist (row.track);
            require (row.track->playlist ()==(forward ? row.before : row.after), "stale_playlist");
            auto target=forward ? row.after : row.before;
            require ((!target && forward && create) || local_list (row.track,target),"unknown_playlist");
        }
        auto apply=[&] (TakeSwitch& row,bool on) {
            auto t=row.track;
            auto dt=t->data_type ();
            if (!row.after) {
                // The native subsection constructor appends a gain event at
                // length when the final knot is at length-1. Clone the exact
                // list before switching and keep the original layering ranks.
                std::vector<std::pair<std::shared_ptr<AudioRegion>,uint64_t>> copies;
                if (mode=="copy" && dt==DataType::AUDIO) {
                    auto contents=row.before->region_list ();
                    for (auto const& r : *contents) {
                        auto audio=std::dynamic_pointer_cast<AudioRegion> (r);
                        require (bool (audio),"invalid_region");
                        copies.emplace_back (clone_audio (audio,true),r->layering_index ());
                    }
                }
                require ((mode=="copy" && dt==DataType::MIDI ? t->use_copy_playlist () : t->use_new_playlist (dt))==0,"playlist_failed");
                row.after=t->playlist ();
                if (!copies.empty ()) {
                    row.after->freeze ();
                    for (auto const& c : copies) row.after->add_region (c.first,c.first->position ());
                    for (auto const& c : copies) c.first->set_layering_index (c.second);
                    row.after->thaw ();
                }
                row.after->set_pgroup_id (stamp);
                if (row.after->name ()!=name) row.after->set_name (name);
            } else {
                require (t->use_playlist (dt,on ? row.after : row.before)==0,"playlist_failed");
                if (create && !on && !session.playlists ()->suspend_unused (row.after)) {
                    t->use_playlist (dt,row.after);
                    throw std::runtime_error ("playlist still in use");
                }
            }
        };
        size_t done=0;
        try {
            for (;done<rows.size ();++done) apply (rows[done],forward);
        } catch (...) {
            while (done) apply (rows[--done],!forward);
            throw;
        }
        session.set_dirty ();
    },0,1},revision);
}

void edit_playlist_set (Json const& a, uint64_t& revision) {
    require (a.contains ("mode") && a["mode"].is_string () && a.contains ("name") && a["name"].is_string ()
        && a.contains ("group") && a["group"].is_string () && a.contains ("tracks") && a["tracks"].is_array ()
        && !a["tracks"].empty () && a["tracks"].size ()<=256);
    auto name=a["name"].get<std::string> (), group=a["group"].get<std::string> (), mode=a["mode"].get<std::string> ();
    bool create=mode=="new" || mode=="copy";
    if (create) require (group.empty () && valid_channel_name (name),"invalid_name");
    else require (name.empty () && ((mode=="use" && !group.empty ()) || (mode=="first" && group.empty ())));
    std::vector<TakeSwitch> rows;
    std::set<std::string> seen;
    auto routes=session.get_routes ();
    for (auto const& id : a["tracks"]) {
        require (id.is_string () && seen.insert (id.get<std::string> ()).second,"invalid_track");
        std::shared_ptr<Track> t;
        for (auto const& r : *routes) if (r->id ().to_s ()==id) t=std::dynamic_pointer_cast<Track> (r);
        ready_for_playlist (t);
        TakeList next;
        if (!create) {
            for (auto const& p : session.playlists ()->playlists_for_track (t)) {
                if (!local_list (t,p)) continue;
                if (mode=="first") {
                    if (!next || p->id ()<next->id ()) next=p;
                } else if (p->pgroup_id ()==group) {
                    require (!next,"ambiguous_group");
                    next=p;
                }
            }
            require (bool (next),"incomplete_group");
            if (next==t->playlist ()) continue;
        }
        rows.push_back ({t,t->playlist (),next});
    }
    switch_playlists (std::move (rows),mode,name,revision);
}

void edit_playlist (std::shared_ptr<Track> const& t, Json const& a, uint64_t& revision) {
    auto ready=[this,t] { ready_for_playlist (t); };
    ready ();
    require (a.contains ("mode") && a["mode"].is_string () && a.contains ("playlist") &&
        a["playlist"].is_string () && a.contains ("name") && a["name"].is_string ());
    auto old=t->playlist ();
    auto name=a["name"].get<std::string> ();
    auto mode=a["mode"].get<std::string> ();
    bool create=mode=="new" || mode=="copy";
    if (mode!="use") require (old->id ().to_s ()==a["playlist"], "stale_playlist");
    if (create || mode=="rename") {
        require (valid_channel_name (name), "invalid_name");
        if (mode=="rename" && old->name ()==name) return;
        require (!session.playlists ()->by_name (name), "name_in_use");
    } else require (name.empty ());
    if (mode=="rename") {
        edit ({[this,old,before=old->name (),name,ready] (double forward) {
            ready ();
            auto label=forward ? name : before;
            require (!session.playlists ()->by_name (label) && old->set_name (label), "name_in_use");
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (mode=="clear") {
        auto regions=old->region_list ();
        if (regions->empty ()) return;
        std::vector<std::pair<std::shared_ptr<Region>,uint64_t>> order;
        for (auto const& r : *regions) {
            require (!r->locked () && !r->position_locked () && !r->video_locked (), "locked_region");
            order.emplace_back (r,r->layering_index ());
        }
        edit ({[this,ready,old,order=std::move (order)] (double forward) {
            ready ();
            old->freeze ();
            for (auto const& item : order) {
                if (forward) old->remove_region (item.first);
                else old->add_region (item.first,item.first->position ());
            }
            if (!forward) for (auto const& item : order) item.first->set_layering_index (item.second);
            old->thaw ();
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    TakeList next;
    if (!create) {
        require (mode=="use");
        for (auto const& p : session.playlists ()->playlists_for_track (t))
            if (p->id ().to_s ()==a["playlist"]) next=p;
        require (local_list (t,next),"unknown_playlist");
        if (next==old) return;
    }
    switch_playlists ({{t,old,next}},mode,name,revision);
}
