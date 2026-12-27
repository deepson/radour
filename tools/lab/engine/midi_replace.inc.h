// SPDX-License-Identifier: GPL-3.0-or-later
// MIDI-03. Track::use_captured_midi_sources partitions the playlist for
// RecNonLayered. Keep the actual region objects, including the native right
// fragments, so previous commands and linked copies keep their identities.
struct MidiReplacement {
    struct Placement {
        std::shared_ptr<MidiRegion> region;
        std::unique_ptr<XMLNode> state;
        Temporal::timepos_t at,offset;
        Temporal::timecnt_t length;
        uint64_t rank;
        explicit Placement (std::shared_ptr<MidiRegion> const& r)
            : region (r), state (&r->get_state ()), at (r->position ()), offset (r->start ()),
              length (r->length ()), rank (r->layering_index ()) {}
        bool same () const {
            return region->position ()==at && region->start ()==offset && region->length ()==length;
        }
    };
    struct Layout {
        std::map<PBD::ID,Placement> items;
        std::string group;
        explicit Layout (std::shared_ptr<Playlist> const& pl) : group (pl->pgroup_id ()) {
            auto list=pl->region_list ();
            for (auto const& r:*list) {
                auto midi=std::dynamic_pointer_cast<MidiRegion> (r);
                require (midi && midi->midi_source (),"protected_clip");
                items.try_emplace (r->id (),midi);
            }
        }
        bool current (std::shared_ptr<Playlist> const& pl) const {
            auto list=pl->region_list ();
            if (list->size ()!=items.size () || pl->pgroup_id ()!=group) return false;
            for (auto const& r:*list) {
                auto i=items.find (r->id ());
                if (i==items.end () || i->second.region!=r || !i->second.same ()) return false;
            }
            return true;
        }
        void install (std::shared_ptr<Playlist> const& pl) const {
            auto list=pl->region_list ();
            std::set<PBD::ID> kept;
            for (auto const& r:*list) {
                auto found=items.find (r->id ());
                if (found!=items.end () && found->second.same ()) kept.insert (r->id ());
                else pl->remove_region (r);
            }
            for (auto const& [id,row]:items) {
                if (kept.count (id)) continue;
                if (!row.same () && row.region->set_state (*row.state,CURRENT_SESSION_FILE_VERSION))
                    throw std::runtime_error ("MIDI placement restore failed");
                pl->add_region (row.region,row.at,1.,false);
            }
            // Native removal compacts ranks. Set all ranks after the final
            // insertion and before thaw so overlap priority is reproducible.
            for (auto const& [id,row]:items) row.region->set_layering_index (row.rank);
            if (pl->pgroup_id ()!=group) pl->set_pgroup_id (group);
            if (!current (pl)) throw std::runtime_error ("incomplete MIDI placement restore");
        }
    };

    std::shared_ptr<MidiTrack> track;
    std::shared_ptr<Playlist> playlist;
    Layout before;
    std::unique_ptr<Layout> after;
    std::set<PBD::ID> sources;

    MidiReplacement (std::shared_ptr<MidiTrack> const& t,samplepos_t start,samplepos_t end)
        : track (t), playlist (t->playlist ()), before (playlist) {
        require (t->freeze_state ()!=Track::Frozen && playlist->time_domain ()==Temporal::BeatTime,
                 "protected_track");
        // Check the half-open punch in the playlist's time domain before
        // arming the writer, including fractional tick rounding at locate.
        auto first=Temporal::timepos_t (Temporal::timepos_t (start).beats ());
        auto last=Temporal::timepos_t (Temporal::timepos_t (end).beats ());
        for (auto const& [id,row]:before.items) {
            auto const& r=row.region;
            sources.insert (r->midi_source ()->id ());
            if (r->end_position ()<=first || (end>0 && r->position ()>=last)) continue;
            require (!r->whole_file () && r->model () && r->time_domain ()==Temporal::BeatTime &&
                     r->can_move () && !r->video_locked () && r->midi_source ()->writable (),"protected_clip");
        }
    }
    void apply (bool forward) const {
        require (after && track->playlist ()==playlist && !playlist->frozen () && !playlist->shared () &&
                 track->freeze_state ()!=Track::Frozen,"protected_take");
        auto const& from=forward ? before : *after;
        auto const& to=forward ? *after : before;
        require (from.current (playlist),"take_conflict");
        playlist->freeze ();
        try {
            to.install (playlist);
        } catch (...) {
            try { from.install (playlist); }
            catch (...) { playlist->thaw (); throw; }
            playlist->thaw ();
            throw;
        }
        playlist->thaw ();
    }
    void finish (std::vector<std::shared_ptr<Region>>& layers,bool cancel) {
        after=std::make_unique<Layout> (playlist);
        for (auto const& [id,row]:after->items) {
            if (!sources.count (row.region->midi_source ()->id ())) layers.push_back (row.region);
        }
        if (cancel || layers.empty ()) {
            if (!before.current (playlist)) apply (false);
            layers.clear ();
        }
    }
};
