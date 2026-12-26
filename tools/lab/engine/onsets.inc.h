// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-12. Detector setup adapted from Ardour (GPL-2.0-or-later)
// Copyright (C) 2008-2012 Carl Hetherington, David Robillard
// Copyright (C) 2008-2017 Paul Davis, 2014-2016 Nick Mainsbridge, 2014-2017 Robin Gareus
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/rhythm_ferret.cc#L226-L423
// Keep preview positions out of session state. Split using a single explicit
// union of session samples, so every microphone receives the same cuts.
Json analyze_onsets (Json const& a, uint64_t revision, bool navigate) {
    require (!capture && requested_scene<0 && (navigate || stopped ()), "stop_first");
    auto number = [&] (char const* field, double lo, double hi) {
        require (a.contains (field) && a[field].is_number (), "clip_value");
        const auto n=a[field].get<double> ();
        require (n>=lo && n<=hi, "clip_value");
        return n;
    };
    auto const rate=session.sample_rate ();
    auto const by_track = navigate && a.contains ("regions") && a["regions"].is_array () && a["regions"].empty ();
    auto const ids=by_track ? LaneIds{} : lane_ids (a,"regions");
    std::set<std::string> wanted (ids.begin (),ids.end ());
    require (ids.size ()==wanted.size (),"unknown_region");
    auto const at = navigate ? samplepos_t (number ("frame",0,session.current_end_sample ())) : 0;
    require (!navigate || (a["frame"].is_number_unsigned () && a.contains ("forward") && a["forward"].is_boolean ()));
    bool forward=navigate && a["forward"]==true;
    size_t count=0;
    auto lanes=audio_lanes (lane_ids (a),count);
    Json report={{"revision",revision},{"regions",Json::array ()}};
    AnalysisFeatureList points;
    size_t total=0;
    auto deadline=std::chrono::steady_clock::now ()+270s;
    for (auto const& lane : lanes) {
        auto pl=lane->playlist ();
        if (by_track) {
            auto pos=pl->find_next_transient (Temporal::timepos_t (at),forward ? 1 : -1);
            if (pos>=0) points.push_back (pos);
            continue;
        }
        auto rows=pl->region_list ();
        auto initial=wanted.size ();
        for (auto const& c:*rows) {
            if (!wanted.erase (c->id ().to_s ())) continue;
            auto r=std::dynamic_pointer_cast<AudioRegion> (c);
            require (r && r->n_channels () && !r->whole_file (),"invalid_region");
            for (uint32_t ch=0;ch<r->n_channels ();++ch)
                require (!std::dynamic_pointer_cast<SilentFileSource> (r->source (ch)) &&
                         r->source_length (ch).samples ()>=r->start_sample ()+r->length_samples (),"invalid_region");
            if (navigate) {
                r->get_transients (points);
                continue;
            }
            AnalysisFeatureList local;
            require (a.contains ("mode") && (a["mode"]=="percussion" || a["mode"]=="note"),"invalid_mode");
            float db=number ("threshold",-80,-6);
            float sensitivity=number ("sensitivity",0,100);
            float peak=number ("peak",0,1);
            float silence=number ("silence",-120,0);
            float interval=number ("interval",0,40);
            float gap=number ("gap",0,100);
            auto fn=number ("function",0,7);
            require (a["function"].is_number_unsigned (),"clip_value");
            if (a["mode"]=="percussion") {
                TransientDetector detector (rate);
                for (uint32_t ch=0;ch<r->n_channels ();++ch) {
                    detector.reset ();
                    detector.set_threshold (db>-80.f ? pow (10.f,db*.05f) : 0.f);
                    detector.set_sensitivity (4,sensitivity);
                    AnalysisFeatureList found;
                    require (!detector.run ("",r.get (),ch,found),"analysis_failed");
                    local.splice (local.end (),found);
                    detector.update_positions (r.get (),ch,local);
                }
            } else {
                OnsetDetector detector (rate);
                for (uint32_t ch=0;ch<r->n_channels ();++ch) {
                    detector.set_function (int (fn));
                    detector.set_silence_threshold (silence);
                    detector.set_peak_threshold (peak);
                    detector.set_minioi (interval);
                    detector.reset ();
                    AnalysisFeatureList found;
                    require (!detector.run ("",r.get (),ch,found),"analysis_failed");
                    local.splice (local.end (),found);
                }
                if (!local.empty ()) OnsetDetector::cleanup_onsets (local,rate,gap);
            }
            local.remove_if ([&] (samplepos_t t) {return t<=0 || t>=r->length_samples ();});
            local.sort ();
            local.unique ();
            for (auto& t:local) t+=r->position_sample ();
            total+=local.size ();
            require (total<=4096,"region_limit");
            require (std::chrono::steady_clock::now ()<deadline,"analysis_failed");
            report["regions"].push_back ({{"region",r->id ().to_s ()},{"times",local}});
            points.splice (points.end (),local);
        }
        require (initial!=wanted.size (),"empty_lane");
    }
    require (wanted.empty (),"unknown_region");
    points.sort ();
    points.unique ();
    if (navigate) {
        if (!points.empty ()) TransientDetector::cleanup_transients (points,rate,3.f);
        report["frame"]=nullptr;
        for (auto t:points) {
            if (t<0 || t>session.current_end_sample ()) continue;
            if (forward && t>at) { report["frame"]=t; break; }
            if (!forward && t<at) report["frame"]=t;
        }
    } else {
        require (points.size ()<=2048,"region_limit");
        report["times"]=points;
    }
    return report;
}

void split_onsets (Json const& a, uint64_t& revision) {
    require (stopped () && !capture && requested_scene<0,"stop_first");
    require (a.contains ("preview_revision") && a["preview_revision"].is_number_unsigned () &&
             a["preview_revision"]==revision,"stale_onsets");
    require (a.contains ("times") && a["times"].is_array () && !a["times"].empty () &&
             a["times"].size ()<=2048,"clip_bounds");
    std::set<samplepos_t> cuts;
    for (auto const& t:a["times"]) {
        require (t.is_number_unsigned () && t<=session.current_end_sample () &&
                 cuts.insert (t.get<samplepos_t> ()).second,"clip_bounds");
    }
    auto ids=lane_ids (a,"regions");
    std::set<std::string> wanted (ids.begin (),ids.end ());
    require (ids.size ()==wanted.size (),"unknown_region");
    auto film=film_route ();
    size_t count=0;
    auto lanes=audio_lanes (lane_ids (a),count);
    std::vector<AudioPlan> plans (lanes.size ());
    std::set<samplepos_t> used;
    for (size_t i=0;i<lanes.size ();++i) {
        auto& plan=plans[i];
        plan.pl=lanes[i]->playlist ();
        auto rows=plan.pl->region_list ();
        auto initial=wanted.size ();
        for (auto const& c:*rows) {
            auto r=std::dynamic_pointer_cast<AudioRegion> (c);
            require (bool (r),"invalid_region");
            AudioPart p {r,r->position_sample (),r->layering_index ()};
            auto end=p.at+r->length_samples ();
            auto it=cuts.upper_bound (p.at);
            if (!wanted.erase (r->id ().to_s ()) || it==cuts.end () || *it>=end) {
                plan.keep.push_back (p);
                continue;
            }
            require (!r->whole_file () && !clip_locked (lanes[i],r,film),"locked_region");
            plan.before.push_back (p);
            auto from=p.at;
            for (;it!=cuts.end () && *it<end;++it) {
                require (++count<=16384,"region_limit");
                used.insert (*it);
                plan.slices.push_back ({p,from,*it,true});
                from=*it;
            }
            plan.slices.push_back ({p,from,end,true});
        }
        require (initial!=wanted.size (),"empty_lane");
    }
    require (wanted.empty (),"unknown_region");
    require (used==cuts,"clip_bounds");
    for (auto& plan:plans) {
        for (auto const& s:plan.slices)
            plan.after.push_back ({section (s.part.region,s.lo,s.hi,true),s.lo,s.part.index});
        plan.slices.clear ();
    }
    apply_audio_plans (std::move (plans),false,revision);
}
