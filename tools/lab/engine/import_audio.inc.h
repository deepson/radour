// SPDX-License-Identifier: GPL-3.0-or-later
// MEDIA-01/02/03. Only accept private copies staged by the GUI session owner.
// libardour opens, converts and copies all channels before any playlist edit.
fs::path staged_media (Json const& entry, fs::path const& stage) const {
    require (entry.is_string (),"invalid_stage");
    auto name=entry.get<std::string> ();
    require (valid_channel_name (name) && name[0]!='.' && name.find ('\0')==std::string::npos,"invalid_stage");
    auto path=stage/name;
    require (fs::is_regular_file (path) && !fs::is_symlink (path) && fs::hard_link_count (path)==1,"invalid_stage");
    return path;
}

// Single reversible placement plan for audio and MIDI. MIDI positions
// remain in the beat domain even across tempo changes and undo/redo.
struct ImportItem {
    std::string label;
    uint32_t channels = 0;
    std::shared_ptr<Region> parent,region;
    timepos_t pos;
    std::shared_ptr<RouteList> routes;
    std::function<void (double)> change;
    std::shared_ptr<Playlist> pl;
    bool keep_parent = false;
};

void commit_import (std::vector<ImportItem> items,bool create,bool pool,samplepos_t end,uint64_t& revision) {
    auto range=session.locations ()->session_range_location ();
    auto prior=pool?timepos_t (Temporal::AudioTime):range->end ();
    // A blank GPUI project starts with five minutes of navigation space.
    // Replace that placeholder only on the first stopped placement, never
    // while rolling, on a library import, or for an existing Ardour project.
    bool pending=false;
    if (auto meta=session.extra_xml ("DAWLabTemplate")) meta->get_property ("empty-range",pending);
    const bool first=pending && !pool && !range->locked () && stopped () &&
                     prior.samples ()==session.sample_rate ()*300 && prior.time_domain ()==Temporal::AudioTime &&
                     session.transport_sample ()<=end && last_playlist_end ()==0;
    edit ({[this,items=std::move (items),create,pool,prior,end,first] (double add) mutable {
        require (graph_editable () && (add || stopped ()),"stop_first");
        auto range=session.locations ()->session_range_location ();
        if (!pool) require (range && (!range->locked () || (!first && end<=prior.samples ())),"locked_range");
        auto apply=[&] (ImportItem& item,bool forward) {
            if (pool) {item.parent->set_whole_file (forward);return;}
            if (forward) {
                if (create) {
                    item.change (1.);
                    item.pl=std::dynamic_pointer_cast<Track> (item.routes->front ())->playlist ();
                }
                item.parent->set_whole_file (true);
                try {item.pl->add_region (item.region,item.pos);}
                catch (...) {
                    if (!item.keep_parent) item.parent->set_whole_file (false);
                    if (create) item.change (0.);
                    throw;
                }
            } else {
                item.pl->remove_region (item.region);
                if (create) {
                    try {item.change (0.);}
                    catch (...) {item.pl->add_region (item.region,item.pos);throw;}
                }
                if (!item.keep_parent) item.parent->set_whole_file (false);
            }
        };
        size_t done=0;
        try {
            for (;done<items.size ();++done) apply (items[done],add!=0.);
            if (first) {
                set_range_end (range, add ? timepos_t (end) : prior);
                session.extra_xml ("DAWLabTemplate",true)->set_property ("empty-range",!add);
            } else if (!pool && end>prior.samples ()) {
                if (add) extend_range (range,end);
                else set_range_end (range,prior);
            }
        } catch (...) {
            while (done) apply (items[--done],add==0.);
            throw;
        }
        session.set_dirty ();
    },0,1},revision);
}

#include "import_midi.inc.h"

void import_audio (Json const& a, samplepos_t at, uint64_t& revision) {
    require (!sampling && !audition && graph_editable (), "stop_first");
    require (a.contains ("directory") && a["directory"].is_string () && a.contains ("files") &&
             a["files"].is_array () && !a["files"].empty () && a["files"].size ()<=16 &&
             a.contains ("track") && a["track"].is_string ());
    auto const folder=a["directory"].get<std::string> ();
    require (folder.size ()==22 && folder.substr (0,16)==".dawlab-import-0" &&
             folder.find_first_not_of ("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",16)==std::string::npos,"invalid_stage");
    auto const stage=file.path ().parent_path () / folder;
    require (!fs::is_symlink (stage) && fs::is_directory (stage),"invalid_stage");
    const bool stamped = a["op"] == "clip.import_stamped";
    require (!stamped || (a.contains ("midi") && a["midi"] == false && a.contains ("positions") &&
                          a["positions"].is_array () && a["positions"].size () == a["files"].size () &&
                          a["track"] != "sources"), "clip_frame");
    if (a.value ("midi",false)) return import_midi (a,stage,at,revision);
    const auto id=a["track"].get<std::string> ();
    const bool create=id=="new", pool=id=="sources";
    size_t count=0;
    auto film=film_route ();
    std::shared_ptr<Playlist> dest;
    if (!create && !pool) {
        auto t=audio_lanes ({id},count).front ();
        dest=t->playlist ();
        require (id!=film && t->freeze_state ()!=Track::Frozen && !dest->frozen () &&
                 dest->time_domain ()==Temporal::AudioTime,"invalid_track");
    } else {
        for (auto const& route:*tracks) {
            auto t=std::dynamic_pointer_cast<AudioTrack> (route);
            if (t && t->playlist ()) count+=t->playlist ()->region_list ()->size ();
        }
    }
    require (count+a["files"].size ()<=16384,"region_limit");
    auto range=session.locations ()->session_range_location ();
    require (pool || (range && session.current_start_sample ()<=at && at<=session.current_end_sample ()+session.sample_rate ()*86400LL),"clip_bounds");
    if (create) require (session.get_routes ()->size ()+a["files"].size ()<=256,"strip_limit");
    ImportStatus status {};
    status.total=a["files"].size ();
    status.current=1;
    status.quality=SrcBest;
    status.midi_track_name_source=SMFFileAndTrackName;
    status.replace_existing_source=false;
    status.split_midi_channels=false;
    status.import_markers=false;
    std::vector<ImportItem> items;
    uint64_t total=0;
    samplecnt_t estimated=0;
    for (auto const& entry:a["files"]) {
        auto path=staged_media (entry,stage);
        require (!SMFSource::safe_midi_file_extension (path.string ()),"import_format");
        SoundFileInfo info {};
        std::string error;
        require (AudioFileSource::get_soundfile_info (path,info,error) && info.channels>0 && info.channels<=(pool?16:2) &&
                 info.length>0 && info.samplerate>=8000 && info.samplerate<=384000 &&
                 info.length<=int64_t (info.samplerate)*60*60*4,"import_format");
        total+=info.channels;
        const auto length=static_cast<samplecnt_t> (std::ceil (double(info.length)*session.sample_rate ()/info.samplerate));
        status.paths.push_back (path);
        ImportItem item {};
        if (stamped) {
            // Validate every independent destination before importing any media.
            auto const& value = a["positions"][items.size ()];
            require (value.is_number_unsigned () && value.get<uint64_t> () <= (1ULL<<48), "clip_frame");
            auto const pos = value.get<samplepos_t> ();
            require ((!items.empty () || pos == at) && pos >= session.current_start_sample () &&
                     pos <= session.current_end_sample () + session.sample_rate ()*86400LL, "clip_bounds");
            item.pos = timepos_t (pos);
            estimated = std::max<samplecnt_t> (estimated, pos - at + length);
        } else {
            estimated = create ? std::max (estimated, length) : estimated+length;
        }
        item.label=path.stem ().string ();
        item.channels=info.channels;
        item.pl=dest;
        if (create) {
            item.routes=std::make_shared<RouteList> ();
            item.change=plan_channels ({{"kind","track"},{"channels",item.channels},{"count",1u},
                {"name",item.label},{"master",true}},item.routes,true).apply;
        }
        items.push_back (std::move (item));
    }
    require (pool || !range->locked () || at+estimated<=session.current_end_sample (),"locked_range");
    // All validation above precedes the first media write. ImportStatus
    // removes partial audio on cancellation in libardour's import_files.
    session.import_files (status);
    require (!status.cancel && status.sources.size ()==total,"import_failed");
    auto source=status.sources.begin ();
    samplepos_t end=at;
    for (auto& item:items) {
        SourceList group;
        for (uint32_t c=0;c<item.channels;++c) {
            auto wav=std::dynamic_pointer_cast<AudioFileSource> (*source++);
            require (wav && wav->length ().samples ()>0 && (group.empty ()||wav->length ()==group.front ()->length ()),"import_failed");
            rendered_audio[wav->id ().to_s ()]=fs::path (wav->path ()).filename ().string ();
            group.push_back (wav);
        }
        if (!stamped) item.pos=timepos_t (create?at:end);
        auto length=group.front ()->length ();
        end=std::max (end,item.pos.samples ()+length.samples ());
        PBD::PropertyList whole;
        whole.add (ARDOUR::Properties::name,RegionFactory::new_region_name (item.label));
        whole.add (ARDOUR::Properties::start,timecnt_t (Temporal::AudioTime));
        whole.add (ARDOUR::Properties::length,length);
        whole.add (ARDOUR::Properties::whole_file,true);
        item.parent=std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (group,whole,true));
        require (bool (item.parent),"import_failed");
        if (!pool) {
            PBD::PropertyList props;
            props.add (ARDOUR::Properties::name,RegionFactory::new_region_name (item.label));
            props.add (ARDOUR::Properties::whole_file,false);
            item.region=std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (item.parent,props,true));
            require (bool (item.region),"import_failed");
        }
    }
    commit_import (std::move (items),create,pool,end,revision);
}
