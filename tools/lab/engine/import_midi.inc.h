// SPDX-License-Identifier: GPL-3.0-or-later
// MEDIA-01/02/03. Use the same Session import and per-track SMF sources
// as gtk2_ardour/editor_audio_import.cc. Do not apply a tempo map implicitly.
std::shared_ptr<Playlist> midi_destination (std::string const& id, samplepos_t at) const {
    if (id=="sources") return nullptr;
    auto range=session.locations ()->session_range_location ();
    require (range && session.current_start_sample ()<=at && at<=session.current_end_sample (),"clip_bounds");
    if (id=="new") return nullptr;
    std::shared_ptr<Playlist> dest;
    for (auto const& r:*tracks) if (r->id ().to_s ()==id) {
        auto t=std::dynamic_pointer_cast<MidiTrack> (r);
        if (t && t->active () && t->freeze_state ()!=Track::Frozen) dest=t->playlist ();
    }
    require (dest && !dest->frozen () && !dest->shared (),"invalid_track");
    timepos_t start (timepos_t (at).beats ());
    auto list=dest->region_list ();
    for (auto const& r:*list) require (start<r->position () || start>=r->end_position (),"overlap");
    return dest;
}

void midi_placements (Json const& a, samplepos_t at, std::vector<std::shared_ptr<Region>> parents,
                      bool existing, uint64_t& revision) {
    auto const id=a.at ("track").get<std::string> ();
    bool const create=id=="new", pool=id=="sources";
    bool const synth=a.value ("synth",true);
    require (!parents.empty () && parents.size ()<=32,"midi_count");
    auto range=session.locations ()->session_range_location ();
    if (create) require (session.get_routes ()->size ()+parents.size ()<=256,"strip_limit");
    require (!existing || !(create || pool),"invalid_track");
    auto dest=midi_destination (id,at);
    size_t clips=0, events=0;
    auto count=[&] (auto const& m) {
        if (!m) return;
        auto lock=m->read_lock ();
        ++clips;
        events+=m->notes ().size ();
        for (auto const& c:m->controls ()) {
            if (c.first.type ()==MidiCCAutomation && c.second->list ()) events+=c.second->list ()->size ();
        }
    };
    if (!pool) midi_regions ([&] (auto, auto r) { count (r->model ()); });
    std::vector<ImportItem> items;
    timepos_t start (timepos_t (at).beats ());
    auto tail=start;
    for (auto const& parent:parents) {
        auto src=std::dynamic_pointer_cast<MidiRegion> (parent);
        require (src && src->model () && src->length ().beats ().to_ticks ()>0,"invalid_midi");
        count (src->model ());
        require (events<50000 && clips<=4096,"music_limit");
        ImportItem item {};
        item.parent=parent;
        item.keep_parent=existing;
        item.pos=create?start:tail;
        timepos_t until (item.pos.beats ()+src->length ().beats ());
        require (until>item.pos,"invalid_midi");
        if (tail<until) tail=until;
        item.pl=dest;
        if (dest) {
            auto list=dest->region_list ();
            for (auto const& r:*list)
                require (until<=r->position () || item.pos>=r->end_position (),"overlap");
        }
        if (create) {
            auto name=src->name ();
            if (!valid_channel_name (name)) name="MIDI";
            item.routes=std::make_shared<RouteList> ();
            item.change=plan_channels ({{"op","console.create_at"},{"at","last"},{"target",""},
                {"kind","midi"},{"channels",1u},{"count",1u},{"name",name},{"master",synth},
                {"instrument",synth?"reasonable":"none"}},item.routes).apply;
        }
        items.push_back (std::move (item));
    }
    require (pool || (!existing && !range->locked ()) || tail.samples ()<=range->end ().samples (),"clip_bounds");
    if (!pool) for (auto& item:items) {
        PBD::PropertyList props;
        props.add (ARDOUR::Properties::name,item.parent->name ());
        props.add (ARDOUR::Properties::whole_file,false);
        item.region=RegionFactory::create (item.parent,props);
        require (bool (item.region),"missing_source");
    }
    commit_import (std::move (items),create,pool,tail.samples (),revision);
}

void import_midi (Json const& a, fs::path const& stage, samplepos_t at, uint64_t& revision) {
    midi_destination (a.at ("track").get<std::string> (),at);
    ImportStatus status {};
    status.total=a["files"].size ();
    status.current=1;
    status.quality=SrcBest;
    status.midi_track_name_source=SMFTrackNumber;
    status.replace_existing_source=false;
    status.split_midi_channels=a.value ("split",false);
    status.import_markers=false;
    // The Rust owner validates SMF framing, track counts and time before staging.
    // The native helper still validates each filename and file independently.
    for (auto const& entry:a["files"]) {
        auto path=staged_media (entry,stage);
        require (SMFSource::safe_midi_file_extension (path.string ()) && fs::file_size (path)<=64*1024*1024,"invalid_midi");
        status.paths.push_back (path);
    }
    session.import_files (status);
    require (!status.cancel && !status.sources.empty () && status.sources.size ()<=32,"import_failed");
    std::vector<std::shared_ptr<Region>> parents;
    for (auto const& source:status.sources) {
        auto smf=std::dynamic_pointer_cast<SMFSource> (source);
        require (smf && smf->length ().beats ().to_ticks ()>0,"invalid_midi");
        smf->set_allow_remove_if_empty (false);
        PBD::PropertyList props;
        props.add (ARDOUR::Properties::name,fs::path (smf->name ()).stem ().string ());
        props.add (ARDOUR::Properties::start,timecnt_t (Temporal::BeatTime));
        props.add (ARDOUR::Properties::length,smf->length ());
        props.add (ARDOUR::Properties::automatic,true);
        props.add (ARDOUR::Properties::whole_file,true);
        props.add (ARDOUR::Properties::opaque,session.config.get_draw_opaque_midi_regions ());
        auto parent=RegionFactory::create (source,props);
        require (bool (parent),"missing_source");
        // Until commit succeeds this source must not appear in the pool.
        parent->set_whole_file (false);
        parents.push_back (parent);
    }
    midi_placements (a,at,std::move (parents),false,revision);
}
