// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-06. See gtk2_ardour/automation_time_axis.cc (cut_copy_clear_one,
// paste_one) and libs/evoral/ControlList.cc. Keep an independent snapshot
// in the native parameter scale, never references to a removable plug-in.
struct CurveClipboard {
    std::string kind;
    Temporal::TimeDomain domain = Temporal::AudioTime;
    PointMap offsets;
} curve_clipboard;

// false is a clipboard-only copy. Validation and guard calculation run
// against the old list, before any changes to the live automation.
bool splice_curve (Json const& a, FxEvents const& original, PointMap& points, samplepos_t end,
                   std::string const& kind, double base, size_t limit,
                   std::function<double (double,double)> const& adjust) {
    using Temporal::timepos_t;
    auto domain=original.time_domain ();
    auto pos=[&] (char const* k) {
        require (a.contains (k) && a[k].is_number_unsigned () && a[k]<=end,"curve_time");
        timepos_t t (a[k].get<samplepos_t> ());
        t.set_time_domain (domain);
        require (t.samples ()>=0 && t.samples ()<=end,"curve_time");
        return t;
    };
    auto start=pos ("start"), finish=pos ("end");
    auto mode=a.value ("mode","");
    bool paste=mode=="paste", copy=mode=="copy", cut=mode=="cut", shift=mode=="offset";
    require (paste || copy || cut || shift || mode=="delete","curve_mode");
    require (a.contains ("delta") && a["delta"].is_number (),"curve_value");
    auto delta=a["delta"].get<double> ();
    require (std::isfinite (delta) && (shift ? delta!=0 : delta==0),"curve_value");
    require (paste ? start==finish : start<finish,"curve_range");
    require (paste || !original.empty (),"empty_curve");
    auto value=[&] (timepos_t const& t) {
        return original.empty () ? base : original.eval (t);
    };
    auto guard=[&] (timepos_t t, bool left) {
        if (domain==Temporal::AudioTime) return timepos_t (t.samples ()+(left ? -64 : 64));
        return left ? t.decrement () : t.increment ();
    };
    auto preserve=[&] {
        auto l=guard (start,true), r=guard (finish,false);
        if (l>=timepos_t (domain) && points.lower_bound (l)==points.lower_bound (start))
            points[l]=value (l);
        if (r.samples ()<=end && points.upper_bound (finish)==points.upper_bound (r))
            points[r]=value (r);
    };
    CurveClipboard fresh;
    if (paste) {
        auto const& buf=curve_clipboard;
        require (!buf.offsets.empty (),"empty_curve_buffer");
        require (kind==buf.kind && domain==buf.domain,"incompatible_curve");
        finish=start+buf.offsets.rbegin ()->first;
        require (finish.samples ()<=end,"curve_time");
        preserve ();
        points.erase (points.lower_bound (start),points.upper_bound (finish));
        for (auto const& item : buf.offsets) {
            double raw=item.second;
            require (raw>=original.descriptor ().lower && raw<=original.descriptor ().upper,"curve_value");
            points[start+item.first]=raw;
        }
    } else {
        auto left=value (start), right=value (finish);
        if (copy || cut) {
            fresh.kind=kind;
            fresh.domain=domain;
            fresh.offsets[timepos_t (domain)]=left;
            for (auto it=points.upper_bound (start);it!=points.end () && it->first<finish;++it)
                fresh.offsets[timepos_t (start.distance (it->first))]=it->second;
            fresh.offsets[timepos_t (start.distance (finish))]=right;
            if (copy) {
                curve_clipboard=std::move (fresh);
                return false;
            }
        }
        if (shift) {
            preserve ();
            points[start]=left;
            points[finish]=right;
            for (auto it=points.lower_bound (start);it!=points.end () && it->first<=finish;++it)
                it->second=adjust (it->second,delta);
        } else {
            // Preserve both evaluated boundary values, including exact hits.
            points.erase (points.lower_bound (start),points.upper_bound (finish));
            points[start]=left;
            points[finish]=right;
        }
    }
    require (points.size ()<=limit,"curve_full");
    samplepos_t last=-1;
    for (auto const& p : points) {
        require (p.first.samples ()>last && std::isfinite (p.second),"curve_resolution");
        last=p.first.samples ();
    }
    if (cut) curve_clipboard=std::move (fresh);
    return true;
}
