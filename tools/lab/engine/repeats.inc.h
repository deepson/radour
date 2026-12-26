// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-08. Like Editor::duplicate_some_regions the step is the span of
// the entire selection. Keep the final fraction of that span, including
// the gaps. Don't pass fractional float counts to Playlist::duplicate:
// timecnt_t::scale can truncate the remainder before scaling.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_ops.cc#L5180
void repeat_audio (Json const& a, bool range, double times, uint64_t& revision) {
    auto mode=a.value ("ripple","");
    require (mode=="off" || mode=="selected" || mode=="all_audio", "invalid_mode");
    auto tracks=lane_ids (a);
    size_t total=0;
    auto lanes=audio_lanes (tracks,total);
    auto film=film_route ();
    std::set<std::string> ids;
    Intervals spans;
    auto last=session.current_end_sample ();
    samplepos_t first=last, end=0;
    if (range) {
        auto parts=selection_spans (a);
        std::sort (parts.begin (),parts.end ());
        for (auto const& part : parts) {
            require (part.second<=last, "clip_bounds");
            if (spans.empty () || spans.back ().second<part.first) spans.push_back (part);
            else spans.back ().second=std::max (spans.back ().second,part.second);
        }
        first=spans.front ().first;
        end=spans.back ().second;
    } else {
        auto regions=lane_ids (a,"regions");
        ids.insert (regions.begin (),regions.end ());
        require (ids.size ()==regions.size (), "unknown_region");
    }
    struct Part {
        AudioClip region;
        size_t lane;
        samplepos_t left,right;
    };
    std::vector<Part> parts;
    auto full=size_t (times);
    for (size_t i=0;i<lanes.size ();++i) {
        auto rows=lanes[i]->playlist ()->region_list ();
        auto initial=parts.size ();
        for (auto const& original : *rows) {
            auto lo=original->position_sample (), hi=lo+original->length_samples ();
            auto append=[&](samplepos_t l,samplepos_t h) {
                auto r=std::dynamic_pointer_cast<AudioRegion> (original);
                require (r && !r->whole_file () && !clip_locked (lanes[i],r,film,true), "locked_region");
                require (h-l>=64, "clip_bounds");
                parts.push_back ({r,i,l,h});
                require (parts.size ()*full<=4096 && total+parts.size ()*full<=16384, "region_limit");
            };
            if (range) {
                for (auto const& [l,h] : spans) {
                    if (l>=hi) break;
                    if (h>lo) append (std::max (lo,l),std::min (hi,h));
                }
            } else if (ids.erase (original->id ().to_s ())) {
                append (lo,hi);
                first=std::min (first,lo);
                end=std::max (end,hi);
            }
        }
        require (range || parts.size ()!=initial, "empty_lane");
    }
    require (ids.empty (), "unknown_region");
    require (!parts.empty () && first<end && end<=last, "clip_bounds");
    auto step=end-first;
    require (step<=(last-end)/samplecnt_t (full), "clip_bounds");
    auto length=samplecnt_t (std::llround (times*step));
    require (length<=last-end, "clip_bounds");
    std::stable_sort (parts.begin (),parts.end (),[](auto const& x,auto const& y) {
        return x.region->layering_index ()<y.region->layering_index ();
    });
    // Templates remain unregistered until the full plan, destinations and
    // ripple have passed validation. A repeat never replaces the clipboard.
    std::vector<std::vector<AudioPiece>> copies (lanes.size ());
    size_t n=0;
    for (samplecnt_t at=0;at<length;at+=step) {
        for (auto const& p : parts) {
            auto delay=at+p.left-first;
            if (delay>=length) continue;
            auto stop=std::min (p.right,p.left+length-delay);
            require (stop-p.left>=64, "clip_bounds");
            ++n;
            require (n<=4096 && total+n<=16384, "region_limit");
            auto r=p.region;
            if (p.left!=r->position_sample () || stop-p.left!=r->length_samples ())
                r=section (r,p.left,stop,false);
            copies[p.lane].push_back ({r,delay,p.region->layering_index (),at});
        }
    }
    paste_parts (tracks,end,revision,mode!="off",mode=="all_audio",copies,length);
}
