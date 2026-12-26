// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-13. Both paths use the detector behind StripSilenceDialog. Its
// inclusive intervals are offsets in source media, not timeline samples.
Json strip_silence (Json const& a, uint64_t& revision, bool apply) {
    require (!capture && requested_scene<0 && stopped (),"stop_first");
    if (apply && a.contains ("preview_revision"))
        require (a["preview_revision"].is_number_unsigned () && a["preview_revision"]==revision,"stale_silence");
    require (a.contains ("threshold") && a["threshold"].is_number (),"clip_value");
    auto db=a["threshold"].get<double> ();
    require (db>=-120 && db<=0,"clip_value");
    auto length=[&] (char const* field, int min) {
        require (a.contains (field) && a[field].is_number_unsigned () &&
                 a[field]>=min && a[field]<=2147483647,"clip_value");
        return a[field].get<samplecnt_t> ();
    };
    auto minimum=length ("minimum",1), fade=length ("fade",0);
    auto ids=lane_ids (a,"regions");
    std::set<std::string> wanted (ids.begin (),ids.end ());
    require (ids.size ()==wanted.size (),"unknown_region");
    auto film=film_route ();
    size_t count=0, intervals=0, possible=0;
    auto lanes=audio_lanes (lane_ids (a),count);
    AudioIntervalMap map;
    Json result={{"revision",revision},{"regions",Json::array ()}};
    std::vector<AudioPlan> plans (lanes.size ());
    auto deadline=std::chrono::steady_clock::now ()+270s;
    for (size_t i=0;i<lanes.size ();++i) {
        auto& plan=plans[i];
        plan.pl=lanes[i]->playlist ();
        auto rows=plan.pl->region_list ();
        auto initial=wanted.size ();
        for (auto const& c : *rows) {
            auto r=std::dynamic_pointer_cast<AudioRegion> (c);
            require (bool (r),"invalid_region");
            AudioPart p {r,r->position_sample (),r->layering_index ()};
            if (!wanted.erase (r->id ().to_s ())) {
                plan.keep.push_back (p);
                continue;
            }
            require (!r->whole_file () && !clip_locked (lanes[i],r,film),"locked_region");
            for (uint32_t ch=0;ch<r->n_channels ();++ch)
                require (!std::dynamic_pointer_cast<SilentFileSource> (r->source (ch)) &&
                         r->source_length (ch).samples ()>=r->start_sample ()+r->length_samples (),"invalid_region");
            InterThreadInfo info;
            auto gaps=r->find_silence (dB_to_coefficient (db),minimum,fade,info);
            require (info.done && !info.cancel && std::chrono::steady_clock::now ()<deadline,"analysis_failed");
            intervals+=gaps.size ();
            require (intervals<=4096,"region_limit");
            Json spans=Json::array ();
            auto pos=r->start_sample ();
            auto end=pos+r->length_samples ();
            for (auto const& gap : gaps) {
                require (gap.first>=pos && gap.second>gap.first && gap.second<end,"analysis_failed");
                spans.push_back ({gap.first-r->start_sample (),gap.second-r->start_sample ()+1});
                if (pos<gap.first) ++possible;
                pos=gap.second;
            }
            result["regions"].push_back ({{"region",r->id ().to_s ()},{"gaps",std::move (spans)}});
            if (gaps.empty ()) {
                plan.keep.push_back (p);
                continue;
            }
            if (pos<end-1) ++possible;
            map.emplace (r,std::move (gaps));
            plan.before.push_back (p);
        }
        require (initial!=wanted.size (),"empty_lane");
    }
    require (wanted.empty (),"unknown_region");
    require (count-map.size ()+possible<=16384,"region_limit");
    result["gaps"]=intervals;
    result["pieces"]=possible;
    result["changed"]=map.size ();
    if (!apply || map.empty ()) return result;
    StripSilence strip (session,map,fade);
    for (auto& plan : plans) {
        for (auto const& p : plan.before) {
            require (strip.run (p.region)==0,"analysis_failed");
            for (auto const& part : strip.results) {
                auto r=std::dynamic_pointer_cast<AudioRegion> (part);
                require (r && r!=p.region && r->length_samples ()>0,"analysis_failed");
                auto at=p.at+r->start_sample ()-p.region->start_sample ();
                require (at>=p.at && at+r->length_samples ()<=p.at+p.region->length_samples (),"clip_bounds");
                plan.after.push_back ({r,at,p.index});
            }
        }
    }
    apply_audio_plans (std::move (plans),false,revision);
    return result;
}
