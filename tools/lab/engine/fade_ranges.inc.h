// SPDX-License-Identifier: GPL-3.0-or-later
// REG-05. Use the same Playlist::fade_range and AudioRegion fade lists as
// the editor. Editing a range may expose additional source material at both
// edges. Validate the entire selection before touching any playlist.
void fade_batch (Json const& a, bool range, samplecnt_t samples, uint64_t& revision) {
    using Temporal::timepos_t;
    require (session.config.get_use_region_fades (), "fades_disabled");
    size_t count=0;
    auto lanes=audio_lanes (lane_ids (a),count);
    auto film=film_route ();
    std::list<TimelineRange> times;
    bool input=false;
    std::set<std::string> ids;
    if (range) {
        auto spans=selection_spans (a);
        std::sort (spans.begin (),spans.end ());
        samplepos_t previous=-1;
        for (auto const& span : spans) {
            require (previous<span.first && span.second-span.first>=64 && span.second<=session.current_end_sample (), "fade_bounds");
            times.emplace_back (timepos_t (span.first),timepos_t (span.second),times.size ());
            previous=span.second;
        }
    } else {
        require (a.contains ("edge") && (a["edge"]=="in" || a["edge"]=="out") && samples>=64, "fade_bounds");
        input=a["edge"]=="in";
        auto regions=lane_ids (a,"regions");
        ids.insert (regions.begin (),regions.end ());
        require (ids.size ()==regions.size (), "unknown_region");
    }
    struct Part {
        AudioClip region;
        ClipMemory before;
        std::shared_ptr<ClipMemory> after;
    };
    std::vector<Part> parts;
    std::vector<std::shared_ptr<Playlist>> owners;
    for (auto const& track : lanes) {
        auto pl=track->playlist ();
        auto initial=parts.size ();
        auto rows=pl->region_list ();
        for (auto const& original : *rows) {
            if (!range && !ids.erase (original->id ().to_s ())) continue;
            auto r=std::dynamic_pointer_cast<AudioRegion> (original);
            require (r && r->time_domain ()==Temporal::AudioTime, "invalid_track");
            auto start=r->position_sample ();
            auto end=start+r->length_samples ();
            auto left=start, right=end;
            auto fi=r->fade_in_active () ? r->fade_in_length ().samples () : 0;
            auto fo=r->fade_out_active () ? r->fade_out_length ().samples () : 0;
            if (range) {
                bool touched=false;
                for (auto const& t : times) {
                    auto side=r->coverage (t.start (),t.end ());
                    auto a0=t.start ().samples (), b0=t.end ().samples ();
                    if (side==Temporal::OverlapStart) {
                        left=a0;
                        fi=b0-a0;
                        touched=true;
                    } else if (side==Temporal::OverlapEnd) {
                        right=b0;
                        fo=b0-a0;
                        touched=true;
                    }
                }
                if (!touched) continue;
            } else if (input) fi=samples;
            else fo=samples;
            require (!r->whole_file () && !clip_locked (track,r,film), "locked_region");
            require (left+r->start_sample ()>=start, "source_bounds");
            for (uint32_t i=0;i<r->n_channels ();++i)
                require (right-start+r->start_sample ()<=r->source_length (i).samples (), "source_bounds");
            require (fi+fo<=right-left, "fade_bounds");
            require (parts.size ()<4096, "region_limit");
            parts.push_back ({r,ClipMemory (r),{}});
        }
        if (parts.size ()!=initial) owners.push_back (pl);
    }
    require (ids.empty (), "unknown_region");
    require (!parts.empty (), "no_edge");
    edit ({[this,parts=std::move (parts),owners,times,input,samples,range] (double v) mutable {
        for (auto const& pl : owners) pl->freeze ();
        try {
            if (!v || parts.front ().after) {
                for (auto& p : parts) (v ? *p.after : p.before).restore (p.region);
            } else if (range) {
                for (auto const& pl : owners) pl->fade_range (times);
            } else {
                for (auto& p : parts) {
                    if (input) {
                        p.region->set_fade_in_length (samples);
                        p.region->set_fade_in_active (true);
                    } else {
                        p.region->set_fade_out_length (samples);
                        p.region->set_fade_out_active (true);
                    }
                }
            }
        } catch (...) {
            for (auto const& pl : owners) pl->thaw ();
            throw;
        }
        for (auto const& pl : owners) pl->thaw ();
        if (v && !parts.front ().after) for (auto& p : parts) p.after=std::make_shared<ClipMemory> (p.region);
        session.set_dirty ();
    },0,1},revision);
}
