// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-11. Adapted from the offline request, options and replacement in
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_timefx.cc#L293-L440
// Copyright (C) 2005-2017 Paul Davis, 2005 Taybin Rutkin, 2006 Hans Fugal,
// 2008-2012 Carl Hetherington, 2014 David Robillard, 2015-2019 Robin Gareus,
// 2015 Nick Mainsbridge. The DSP runs in libardour, on new sources only.
struct OfflineProgress : PBD::Progress {
    TimeFXRequest request;
    std::chrono::steady_clock::time_point deadline = std::chrono::steady_clock::now () + 270s;
    void set_overall_progress (float) override {
        if (std::chrono::steady_clock::now () >= deadline) request.cancel = true;
    }
};

void time_effect (Json const& a, uint64_t& revision, bool reverse) {
    using RB = RubberBand::RubberBandStretcher;
    auto ids=lane_ids (a,"regions");
    std::set<std::string> wanted (ids.begin (),ids.end ());
    require (!ids.empty () && ids.size ()==wanted.size (),"unknown_region");
    auto film=film_route ();
    size_t count=0;
    auto lanes=audio_lanes (lane_ids (a),count);
    std::vector<AudioPlan> plans (lanes.size ());
    samplecnt_t reference=0;
    for (size_t i=0;i<lanes.size ();++i) {
        auto& plan=plans[i];
        plan.pl=lanes[i]->playlist ();
        auto rows=plan.pl->region_list ();
        for (auto const& c:*rows) {
            auto r=std::dynamic_pointer_cast<AudioRegion> (c);
            require (bool (r),"invalid_region");
            AudioPart p {r,r->position_sample (),r->layering_index ()};
            if (!wanted.erase (r->id ().to_s ())) {
                plan.keep.push_back (p);
                continue;
            }
            require (!r->whole_file () && !clip_locked (lanes[i],r,film),"locked_region");
            require (r->length_samples ()>=64 && r->n_channels () &&
                     r->master_sources ().size ()==r->n_channels (),"invalid_region");
            for (uint32_t ch=0;ch<r->n_channels ();++ch) {
                require (!std::dynamic_pointer_cast<SilentFileSource> (r->source (ch)) &&
                         r->source_length (ch).samples ()>=r->start_sample ()+r->length_samples (),"invalid_region");
            }
            if (r->id ().to_s ()==ids.front ()) reference=r->length_samples ();
            plan.before.push_back (p);
        }
        require (!plan.before.empty (),"empty_lane");
    }
    require (reference>0 && wanted.empty (),"unknown_region");
    OfflineProgress progress;
    auto& req=progress.request;
    bool fixed_end=false;
    req.pitch_fraction=1.f;
    req.time_fraction=Temporal::ratio_t (1,1);
    if (!reverse) {
        require (a.contains ("length") && a["length"].is_number_unsigned () &&
                 a["length"]<=session.current_end_sample () && a.contains ("cents") &&
                 a["cents"].is_number () && a.contains ("formants") && a["formants"].is_boolean () &&
                 a.contains ("fixed_end") && a["fixed_end"].is_boolean (),"clip_value");
        auto duration=a["length"].get<samplecnt_t> ();
        float cents=a["cents"].get<float> ();
        require (std::isfinite (cents) && std::abs (cents)<=2400,"pitch_bounds");
        require (!duration || (duration>=64 && duration>=reference*.25 && duration<=reference*4.),"stretch_bounds");
        fixed_end=a["fixed_end"].get<bool> ();
        if (duration && duration!=reference) req.time_fraction=Temporal::ratio_t (duration,reference);
        req.pitch_fraction=std::pow (2.,cents/1200.f);
        if (req.pitch_fraction==1.f && req.time_fraction.is_unity ()) return;
        req.opts=RB::OptionEngineFiner | RB::OptionProcessOffline;
        if (req.pitch_fraction!=1.f) req.opts|=RB::OptionPitchHighQuality;
        if (a["formants"]==true) req.opts|=RB::OptionFormantPreserved;
        // The default "Any" choice in Editor::Editor uses StaffPad.
        // Alt+8 and explicit formant preservation use Rubber Band R3.
        if (req.pitch_fraction==1.f && a["formants"]==false)
            req.algorithm=TimeFXRequest::StaffPad;
    }
    // Complete all bounds and capacity checks before creating any media.
    uint64_t bytes=0;
    for (auto const& plan:plans) for (auto const& p:plan.before) {
        auto const& r=p.region;
        auto len=r->length ().scale (req.time_fraction).samples ();
        auto at=p.at+(fixed_end ? r->length_samples ()-len : 0);
        require (at>=0 && len>=64 && len<=session.current_end_sample ()-at,"clip_bounds");
        if (!reverse) {
            auto stretch=r->stretch ()*req.time_fraction.to_double ();
            auto pitch=r->shift ()*req.pitch_fraction;
            require (stretch>=.125 && stretch<=8. && pitch>=.125 && pitch<=8.,"stretch_bounds");
            auto size=samplecnt_t (r->length_samples ()/r->stretch ());
            auto begin=r->ancestral_start_sample ()+samplecnt_t (r->start_sample ()/r->stretch ());
            require (size>=64 && begin>=0,"invalid_region");
            for (auto const& src:r->master_sources ())
                require (src && !std::dynamic_pointer_cast<SilentFileSource> (src) &&
                         src->length ().samples ()-begin>=size,"source_bounds");
        }
        bytes+=uint64_t (r->n_channels ())*(uint64_t (len)*4+65536);
    }
    require (bytes<fs::space (session.path ()).available,"storage");
    try {
        for (auto& plan:plans) for (auto const& p:plan.before) {
            std::unique_ptr<Filter> fx;
            if (reverse) fx=std::make_unique<ARDOUR::Reverse> (session);
            else if (req.algorithm==TimeFXRequest::StaffPad)
                fx=std::make_unique<SPStretch> (session,req);
            else fx=std::make_unique<RBEffect> (session,req);
            require (fx->run (p.region,&progress)==0 && !req.cancel && fx->results.size ()==1,"render_failed");
            auto result=std::dynamic_pointer_cast<AudioRegion> (fx->results.front ());
            require (result && result!=p.region,"render_failed");
            auto len=result->length_samples ();
            auto at=p.at+(fixed_end ? p.region->length_samples ()-len : 0);
            plan.after.push_back ({result,at,p.index});
            require (len==p.region->length ().scale (req.time_fraction).samples () &&
                     result->n_channels ()==p.region->n_channels (),"render_duration");
            for (uint32_t ch=0;ch<result->n_channels ();++ch)
                require (result->source_length (ch).samples ()>=len,"short_render");
            for (auto const& source:result->sources ()) {
                auto wav=std::dynamic_pointer_cast<AudioFileSource> (source);
                require (bool (wav),"render_failed");
                auto leaf=fs::path (wav->path ()).filename ().string ();
                require (!leaf.empty () && leaf.find ('\\')==std::string::npos,"render_failed");
                rendered_audio[source->id ().to_s ()]=leaf;
            }
            result->set_whole_file (false);
            require (std::chrono::steady_clock::now ()<progress.deadline,"analysis_timeout");
        }
    } catch (...) {
        // Only newly created filter results have been registered. No playlist edits yet.
        for (auto const& plan:plans) for (auto const& p:plan.after) {
            std::weak_ptr<ARDOUR::Region> w=p.region;
            RegionFactory::map_remove (w);
            for (auto const& source:p.region->sources ()) {
                rendered_audio.erase (source->id ().to_s ());
                source->mark_for_remove ();
            }
        }
        throw;
    }
    apply_audio_plans (std::move (plans),false,revision);
}
