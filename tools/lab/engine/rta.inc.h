// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2025 Robin Gareus <robin@gareus.org>
// METER-03. Owner-side adaptation of RTAManager::RTA and RTAWindow.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/rta_manager.cc#L297-L435
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/rta_window.cc#L719-L801
#ifndef RADOUR_RUST_ANALYSIS
using Analyzer=DSP::PerceptualAnalyzer;
#endif
struct RtaTap {
    std::string id;
    std::shared_ptr<Delivery> port;
    Delivery::RTABufferListPtr rings;
#ifdef RADOUR_RUST_ANALYSIS
    std::unique_ptr<RtaMeter> meter;
#else
    std::vector<std::unique_ptr<Analyzer>> filters;
    unsigned offset=0;
#endif
    bool shared=false;
};
mutable std::vector<RtaTap> rta;
mutable bool rta_new=false;
uint64_t rta_token=0;
static constexpr unsigned rta_step=2048;
#ifdef RADOUR_RUST_ANALYSIS
static_assert (rta_step == RtaMeter::step);
#else
static constexpr unsigned rta_block=8192;
#endif

void replace_rta (std::vector<RtaTap> next) {
    // All allocations, planning and releases outside the process lock.
    // Keep references to both generations across the whole hand-off.
    {
        PBD::Mutex::Lock lock (session.engine ().process_lock ());
        for (auto& tap:rta) {
            if (tap.shared) continue;
            tap.port->set_analysis_active (false);
            tap.port->set_analysis_buffers ({});
        }
        for (auto& tap:next) {
            if (!tap.shared) {
                tap.port->set_analysis_buffers (tap.rings);
                tap.port->set_analysis_active (true);
            } else {
                for (auto& rb:*tap.rings) rb->increment_read_idx (rb->read_space ());
            }
        }
        next.swap (rta);
    }
    rta_new=false;
}

Json observe_rta (Json const& a) {
    if (a.is_null ()) {
        replace_rta ({});
        return true;
    }
    require (a.is_object () && a.contains ("routes") && a["routes"].is_array () &&
             a["routes"].size ()<=8 && a.contains ("speed") && a["speed"].is_number_unsigned () &&
             a["speed"]<=4 && a.contains ("warp") && a["warp"].is_number_unsigned () &&
             a["warp"]<=2 && a.contains ("token") && a["token"].is_number_unsigned (), "rta_config");
    auto routes=session.get_routes ();
    unsigned budget=16;
    std::vector<RtaTap> next;
    for (auto const& id:a["routes"]) {
        require (id.is_string (), "rta_route");
        auto match=std::find_if (routes->begin (),routes->end (),[&] (Strip const& r) {
            return !r->is_monitor () && !r->is_auditioner () && r->id ().to_s ()==id;
        });
        if (match==routes->end ()) continue;
        auto& r=*match;
        auto port=r->main_outs ();
        if (!port) continue;
        auto count=port->input_streams ().n_audio ();
        if (!count) continue;
        require (count<=budget, "rta_budget");
        budget-=count;
        require (std::none_of (next.begin (),next.end (),[&](RtaTap const& t){return t.port==port;}),"rta_route");
        bool owned=std::any_of (rta.begin (),rta.end (),[&](RtaTap const& t){return t.port==port;});
        RtaTap tap;
        tap.port=port;
        tap.id=id.get<std::string> ();
        tap.shared=r->is_master () && buffers && buffers->size ()==count;
        require (tap.shared || owned || !port->analysis_active (), "rta_busy");
        if (tap.shared) tap.rings=buffers;
        else tap.rings.reset (new Delivery::RTABufferList);
#ifdef RADOUR_RUST_ANALYSIS
        tap.meter=std::make_unique<RtaMeter> (session.sample_rate (),count,
            a["speed"].get<unsigned> (),a["warp"].get<unsigned> ());
        require (tap.meter->valid (),"rta_config");
#endif
        for (unsigned i=0;i<count;++i) {
            if (!tap.shared) tap.rings->push_back (std::make_shared<Delivery::RTARingBuffer> (session.sample_rate ()));
#ifndef RADOUR_RUST_ANALYSIS
            auto filter=std::make_unique<Analyzer> (session.sample_rate (),rta_block);
            filter->set_wfact (static_cast<Analyzer::Warp> (a["warp"].get<unsigned> ()));
            filter->set_speed (static_cast<Analyzer::Speed> (a["speed"].get<unsigned> ()));
            std::fill_n (filter->ipdata (),rta_block,0.f);
            tap.filters.push_back (std::move (filter));
#endif
        }
        next.push_back (std::move (tap));
    }
    replace_rta (std::move (next));
    rta_token=a["token"].get<uint64_t> ();
    return true;
}

template<class Legacy>
void consume_rta (Legacy& legacy) const {
    for (auto& tap:rta) {
        unsigned n=std::numeric_limits<unsigned>::max ();
        for (auto& rb:*tap.rings) n=std::min<unsigned> (n,rb->read_space ());
        // Bound catch-up after a late controller tick; discard every
        // channel's old samples together. No FFT on the process thread.
        if (n>4*rta_step) {
            for (auto& rb:*tap.rings) rb->increment_read_idx (n-4*rta_step);
            n=4*rta_step;
        }
        while (n>=rta_step) {
#ifdef RADOUR_RUST_ANALYSIS
            bool complete=true;
            for (size_t c=0;c<tap.rings->size ();++c) {
                float* chunk=tap.meter->channel (c);
                if ((*tap.rings)[c]->read (chunk,rta_step)!=rta_step) {
                    complete=false;
                    continue;
                }
                if (tap.shared && n<2*rta_step) legacy (chunk);
            }
            rta_new|=tap.meter->process (complete);
#else
            for (size_t c=0;c<tap.filters.size ();++c) {
                auto& f=tap.filters[c];
                float* chunk=f->ipdata ()+tap.offset;
                (*tap.rings)[c]->read (chunk,rta_step);
                if (tap.shared && n<2*rta_step) legacy (chunk);
                f->process (rta_step);
                rta_new|=f->power ()->_valid;
            }
            tap.offset=(tap.offset+rta_step)%rta_block;
#endif
            n-=rta_step;
        }
    }
}

Json rta_frame () const {
    if (!rta_new || rta.empty ()) return nullptr;
    rta_new=false;
    Json hz=Json::array (), rows=Json::object ();
#ifdef RADOUR_RUST_ANALYSIS
    for (auto const& tap:rta) {
        auto const& meter=*tap.meter;
        if (hz.empty ()) {
            for (size_t i=0;i<meter.frequencies ();++i) hz.push_back (meter.hz (i));
        }
        if (!meter.bins ()) continue;
        auto& points=rows[tap.id]=Json::array ();
        for (size_t i=0;i<meter.bins ();++i) points.push_back (meter.tenths (i));
    }
    if (hz.empty ()) return nullptr;
#else
    auto const& first=rta.front ().filters.front ();
    for (int i=1;i<=first->fftlen ();++i) {
        float f=first->freq_at_bin (i);
        if (f>=15.f && f<=22000.f) hz.push_back (f);
    }
    for (auto& tap:rta) {
        auto& points=rows[tap.id]=Json::array ();
        for (int i=1;i<=first->fftlen ();++i) {
            float f=first->freq_at_bin (i);
            if (f<15.f || f>22000.f) continue;
            float peak=-150.f;
            for (auto const& chan:tap.filters) {
                float db=chan->power_at_bin (i,1.f,true);
                if (std::isfinite (db)) peak=std::max (peak,db);
            }
            points.push_back (int (std::lround (10.f*std::min (peak,60.f))));
        }
    }
#endif
    return {{"token",rta_token},{"hz",std::move (hz)},{"tenths",std::move (rows)}};
}
