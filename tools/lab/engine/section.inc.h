// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-10. Run the Session operation on the stopped owner. Keep its exact
// native commands in the same journal as GPUI edits, never in both stacks.
void arrangement_edit (Json const& a, uint64_t& revision) {
    using namespace Temporal;
    require (stopped () && !capture && !audition && !armed () && requested_scene < 0 &&
             !session.extra_xml ("DAWLabFilm") && !session.current_reversible_command (), "protected_section");
    require (a.contains ("mode") && a.contains ("id") && a["id"].is_string () &&
             a.contains ("at") && a["at"].is_number_integer () && a["at"]>=0 &&
             a["at"]<=session.current_end_sample (), "section_target");
    auto mode = a["mode"];
    require (mode == "copy" || mode == "move" || mode == "delete", "section_mode");
    auto op = mode=="copy" ? CopyPasteSection : mode=="move" ? CutPasteSection : DeleteSection;
    auto tempo = TempoMap::use ();
    require (tempo->n_tempos ()==1 && tempo->n_meters ()==1 && tempo->bartimes ().size ()<=1, "section_tempo");

    Location* first = nullptr;
    Location* last = nullptr;
    auto locs = session.locations ()->list ();
    for (auto item : locs) if (item->id ().to_s () == a["id"]) first=item;
    require (ordinary_location (first) && first->is_section (), "section_missing");
    for (auto item : locs) {
        if (item->is_section () && item->start ()>first->start () && (!last || item->start ()<last->start ())) last=item;
    }
    require (ordinary_location (last) && last->start_sample ()>first->start_sample () &&
             last->start_sample ()<=session.current_end_sample (), "section_open");
    auto start = first->start ();
    auto end = last->start ();
    auto at = op==DeleteSection ? samplepos_t (0) : a["at"].get<samplepos_t> ();
    timepos_t to (at);
    // Preserve the musical boundary exactly, also when a PPQN tick lies
    // halfway between two samples.
    for (auto item : locs) {
        if (item->is_section () && item->start_sample ()==at) to=item->start ();
    }
    if (op==CutPasteSection) {
        require (to != start && (to+start.distance(end)).samples ()<=session.current_end_sample (), "section_target");
    }
    auto earliest = op==DeleteSection ? start : op==CopyPasteSection ? to : std::min (to,start);
    size_t added = 0;
    for (auto item : locs) {
        if (item->is_session_range () || item->is_auto_punch () || item->is_auto_loop ()) continue;
        if (item->locked () && item->end ()>=earliest) throw Rejected {"section_locked"};
        if (op==CopyPasteSection && item->start ()>=start && item->start ()<end) {
            require (!item->scene_change (), "section_scene");
            ++added;
        }
    }
    require (locs.size ()+added<=4096, "location_limit");
    for (auto const& route : *tracks) if (auto track=std::dynamic_pointer_cast<Track> (route)) require (track->freeze_state ()!=Track::Frozen,"section_locked");
    std::vector<std::shared_ptr<Playlist>> all;
    session.playlists ()->get (all);
    std::set<PBD::ID> existing;
    for (auto const& pl : all) {
        require (!pl->frozen (),"section_locked");
        auto regions = pl->region_list ();
        for (auto const& r : *regions) {
            existing.insert (r->id ());
            if (r->end_position ()<=earliest && (op!=CopyPasteSection || r->end_position ()<=start || r->position ()>=end)) continue;
            require (!r->locked () && !r->position_locked () && !r->video_locked () && !r->has_region_fx (), "section_locked");
        }
    }
    struct Stored {
        std::unique_ptr<PBD::UndoTransaction> native;
        size_t commands = 0;
    };
    auto record = std::make_shared<Stored> ();
    edit ({[this,record,start,end,to,op,existing=std::move(existing)] (double forward) mutable {
        Session::StateProtector protector (&session);
        require (!protector.save_in_progress () && stopped () && !capture && !armed () && !audition, "protected_section");
        if (!record->native) {
            require (forward && !session.current_reversible_command (), "protected_section");
            record->native = session.edit_section (start,end,to,op);
            require (record->native && !record->native->empty (), "section_empty");
            record->commands = record->native->size ();
            // AudioRegion::set_state truncates at the last *inclusive*
            // coordinate. Native split/copy can leave a second envelope knot
            // just past it. Canonicalize only fresh pieces before publishing
            // or saving, so the first render matches an independent reopen.
            std::vector<std::shared_ptr<Playlist>> current;
            session.playlists ()->get (current);
            for (auto const& pl : current) {
                auto list = pl->region_list ();
                for (auto const& region : *list) {
                    if (existing.count (region->id ())) continue;
                    auto audio = std::dynamic_pointer_cast<AudioRegion> (region);
                    if (audio && audio->length_samples () > 1)
                        audio->envelope ()->truncate_end (timepos_t (audio->length_samples ()));
                }
            }
            existing.clear ();
        } else {
            // The paired signals batch playlist notifications exactly as UndoHistory.
            require (record->native->size ()==record->commands, "section_history_changed");
            struct Batch {
                PBD::UndoHistory& h;
                explicit Batch (PBD::UndoHistory& h):h(h) { h.BeginUndoRedo (); }
                ~Batch () { h.EndUndoRedo (); }
            } batch (session.history ());
            if (forward) record->native->redo ();
            else record->native->undo ();
        }
        refresh_sections ();
        session.set_dirty ();
    },0,1},revision);
}
