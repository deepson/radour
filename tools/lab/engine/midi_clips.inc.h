// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-03/06/08, ROLL-01. Use the actual MidiPlaylist::split_region,
// Region::trim_to and RegionFactory methods from this Ardour tree. Store
// the actual resulting pieces for redo, including source IDs and offsets.
void midi_clip_edit (Json const& a, uint64_t& revision) {
    using namespace Temporal;
    require (stopped () && !capture && !audition && !armed () && requested_scene < 0, "stop_first");
    require (a.contains ("clip") && a["clip"].is_string ());
    auto op = a["op"].get<std::string> ();
    std::shared_ptr<MidiRegion> r;
    std::shared_ptr<MidiTrack> track;
    size_t count = 0;
    midi_regions ([&] (auto t, auto c) {
        ++count;
        if (a["clip"] == c->id ().to_s ()) {
            require (!r, "shared_playlist");
            r = c;
            track = t;
        }
    });
    auto ready = [] (std::shared_ptr<MidiTrack> const& t) {
        return t && t->freeze_state ()!=Track::Frozen && t->playlist () &&
               !t->playlist ()->frozen () && !t->playlist ()->shared () && t->playlist ()->time_domain ()==BeatTime;
    };
    require (r && ready (track) && !r->whole_file () && r->model () && r->time_domain ()==BeatTime &&
             !r->video_locked () && !r->locked () && r->midi_source ()->writable (), "protected_clip");
    auto pl = track->playlist ();
    if (op=="music.flag") {
        require (a.contains ("flag") && a.contains ("enabled") && a["enabled"].is_boolean ());
        auto flag = a["flag"];
        require (flag=="muted" || flag=="opaque" || flag=="position_locked");
        bool old = flag=="muted" ? r->muted () : flag=="opaque" ? r->opaque () : r->position_locked ();
        edit ({[this,r,flag] (double v) {
            if (flag=="muted") r->set_muted (bool (v));
            else if (flag=="opaque") r->set_opaque (bool (v));
            else r->set_position_locked (bool (v));
            session.set_dirty ();
        },double (old),double (a["enabled"].get<bool> ())},revision);
        return;
    }
    if (op=="music.rename") {
        require (a.contains ("name") && a["name"].is_string ());
        auto name=a["name"].get<std::string> ();
        require (valid_channel_name (name) && Session::session_name_is_legal (name).empty (), "invalid_name");
        if (r->name ()==name) return;
        edit ({[this,r,name,old=r->name ()] (double forward) {
            require (std::static_pointer_cast<Region> (r)->set_name (forward ? name : old), "invalid_name");
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    require (r->can_move (), "locked_region");
    auto rank = r->layering_index ();
    auto pos = r->position ();
    auto end = r->end_position ();
    if (op=="music.delete") {
        edit ({[this,pl,r,pos,rank] (double forward) {
            if (forward) pl->remove_region (r);
            else restore_clip (pl,r,pos,rank);
            session.set_dirty ();
        },0,1}, revision);
        return;
    }
    if (op!="music.crop")
        require (a.contains ("at") && a["at"].is_number_unsigned () &&
                 a["at"]<=session.current_end_sample (), "clip_bounds");
    auto frame = op=="music.crop" ? pos.samples () : a["at"].get<samplepos_t> ();
    // Keep an unchanged beat boundary on a vertical drag. A tick may lie
    // between adjacent frames, so avoid a second conversion in that case.
    auto at = frame==pos.samples () ? pos : frame==end.samples () ? end :
              timepos_t (timepos_t (frame).beats ());
    auto offset = r->start ().beats ().to_ticks ();
    auto length = r->length ().beats ().to_ticks ();
    auto tick = [] (timepos_t p) { return p.beats ().to_ticks (); };
    // A linked duplicate or revealing a hidden tail can grow the snapshot.
    // Refuse the edit before it could make the next snapshot unreadable.
    auto budget = [&] (int64_t first, int64_t last, bool replace = false) {
        size_t used=0;
        midi_regions ([&] (auto, auto c) {
            auto m=c->model ();
            if (!m) return;
            auto lock=m->read_lock ();
            auto from=tick (c->start ());
            auto until=from+c->length ().beats ().to_ticks ();
            auto add = [&] (int64_t n) {
                if ((!replace || c!=r) && n>=from && n<until) ++used;
                if (c==r && n>=first && n<last) ++used;
                require (used<50000, "music_limit");
            };
            for (auto const& n : m->notes ()) add (n->time ().to_ticks ());
            for (auto const& patch : m->patch_changes ()) add (patch->time ().to_ticks ());
            for (auto const& pair : m->controls ()) {
                if (!midi_lane_type (pair.first.type ()) || !pair.second->list ()) continue;
                for (auto* p : pair.second->list ()->events ()) add (tick (p->when));
            }
        });
    };
    if (op=="music.crop") {
        auto bounds = [] (Json const& x) {
            return x.is_array () && x.size () == 2 && x[0].is_number_unsigned () &&
                   x[1].is_number_unsigned () && x[0] < x[1] && x[1] <= 1000000000;
        };
        require (a.contains ("source") && a.contains ("start") && a["start"].is_number_unsigned () &&
                 a.contains ("before") && bounds (a["before"]) && a.contains ("after") && bounds (a["after"]), "clip_bounds");
        auto info = source_view (r);
        require (a["source"] == info["source"] && a["start"] == info["start"] &&
                 a["before"] == info["bounds"], "stale_midi_bounds");
        if (a["before"] == a["after"]) return;
        auto first = a["after"][0].get<int64_t> (), last = a["after"][1].get<int64_t> ();
        require (first >= info["allowed"][0] && last <= info["allowed"][1], "clip_bounds");
        auto origin = tick (pos) - offset;
        auto lo = timepos_t::from_ticks (origin+first), hi = timepos_t::from_ticks (origin+last);
        require (hi.samples () <= session.current_end_sample () && hi.samples () > lo.samples (), "clip_bounds");
        budget (first,last,true);
        edit ({[this,r,pos,end,lo,hi,first,offset] (double forward) {
            require (stopped () && !capture && !audition && !armed () && requested_scene < 0, "stop_first");
            auto matches = [&] (bool next) {
                return r->position () == (next ? lo : pos) && r->end_position () == (next ? hi : end) &&
                       r->start ().beats ().to_ticks () == (next ? first : offset);
            };
            require (matches (!forward) && r->can_move () && !r->locked (), "stale_midi_bounds");
            auto trim = [&] (bool next) {
                auto from = next ? lo : pos;
                r->trim_to (from,from.distance (next ? hi : end));
            };
            trim (forward);
            if (!matches (forward)) {
                trim (!forward);
                require (false, "clip_bounds");
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (op=="music.trim") {
        require (a.contains ("edge") && (a["edge"]=="left" || a["edge"]=="right"));
        auto lo = a["edge"]=="left" ? at : pos;
        auto hi = a["edge"]=="right" ? at : end;
        if (lo==pos && hi==end) return;
        auto off=offset+tick(lo)-tick(pos);
        require (off>=0 && hi>lo, "clip_bounds");
        if (lo<pos || hi>end) budget (off,off+tick(hi)-tick(lo),true);
        edit ({[this,r,pos,end,lo,hi] (double forward) {
            auto left = forward ? lo : pos;
            auto right = forward ? hi : end;
            r->trim_to (left,left.distance (right));
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (op=="music.transfer") {
        require (a.contains ("track") && a["track"].is_string () && a.contains ("mode") &&
                 (a["mode"]=="move" || a["mode"]=="link" || a["mode"]=="fork"));
        std::shared_ptr<MidiTrack> dest;
        for (auto const& t : *tracks)
            if (a["track"]==t->id ().to_s ()) dest=std::dynamic_pointer_cast<MidiTrack> (t);
        require (ready (dest), "invalid_track");
        auto to=dest->playlist ();
        require (dest==track || to!=pl, "shared_playlist");
        require ((at+r->length ()).samples ()<=session.current_end_sample (), "clip_bounds");
        bool copy=a["mode"]!="move";
        if (!copy && to==pl) {
            if (at==pos) return;
            edit ({[this,r,at,pos] (double forward) {
                r->set_position (forward ? at : pos);
                session.set_dirty ();
            },0,1},revision);
            return;
        }
        auto part=r;
        if (copy) {
            require (count<4096, "music_limit");
            budget (offset,offset+length);
            if (a["mode"]=="fork") {
                auto parent=RegionFactory::create (r,true,true,nullptr);
                require (bool (parent), "missing_source");
                // MidiRegion::clone creates the whole-file parent. Playlist::add_region
                // would silently substitute another object for it and break undo.
                part=std::dynamic_pointer_cast<MidiRegion> (RegionFactory::create (parent,parent->derive_properties ()));
            } else {
                // A link is explicit, independent of midi-copy-is-fork.
                auto props=r->derive_properties (false);
                std::string name;
                RegionFactory::region_name (name,r->name (),false);
                props.add (Properties::name,name);
                part=std::dynamic_pointer_cast<MidiRegion> (RegionFactory::create (r,props));
            }
            require (part && !part->whole_file () && part->model () && (part->midi_source ()==r->midi_source ())==(a["mode"]=="link"), "missing_source");
        }
        edit ({[this,pl,to,part,pos,rank,copy,at] (double forward) {
            if (forward) {
                if (!copy) pl->remove_region (part);
                to->add_region (part,at,1.,false);
            } else {
                to->remove_region (part);
                if (!copy) restore_clip (pl,part,pos,rank);
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    require (op=="music.split" && count<4096 && at>pos && at<r->nt_last (), "clip_bounds");
    edit ({[this,pl,r,pos,rank,at,parts=std::vector<std::shared_ptr<Region>>{}] (double forward) mutable {
        if (!forward) {
            for (auto const& p : parts) pl->remove_region (p);
            restore_clip (pl,r,pos,rank);
        } else if (parts.empty ()) {
            std::set<PBD::ID> old;
            auto before=pl->region_list ();
            for (auto const& item:*before) old.insert (item->id ());
            pl->split_region (r,at);
            auto after=pl->region_list ();
            for (auto const& item:*after) if (!old.count (item->id ())) parts.push_back (item);
            if (parts.size ()!=2) {
                for (auto const& p:parts) pl->remove_region (p);
                if (std::find (after->begin (),after->end (),r)==after->end ()) restore_clip (pl,r,pos,rank);
                throw Rejected {"split_failed"};
            }
        } else {
            pl->remove_region (r);
            for (auto const& p : parts) pl->add_region (p,p->position (),1.,false);
        }
        session.set_dirty ();
    },0,1},revision);
}
