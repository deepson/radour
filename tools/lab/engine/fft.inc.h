// SPDX-License-Identifier: GPL-3.0-or-later
// METER-03. Adapted from Ardour 9.8 (GPL-2.0-or-later)
// Copyright (C) 2006-2009 David Robillard, 2006-2017 Paul Davis
// Copyright (C) 2006 Sampo Savolainen, 2007 Doug McLain
// Copyright (C) 2009-2012 Carl Hetherington, 2014-2017 Robin Gareus
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/analysis_window.cc#L219-L356
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/fft_graph.cc#L120-L148
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/fft_result.cc#L49-L125

// Offline, owner thread only. No planner or playlist access in the audio cycle.
struct SelectionFFT {
    static constexpr int width=16384;
    // FFTResult leaves its very last bin unused. Do not send it.
    static constexpr int bins=width/2-1;
    Sample data[width],mix[width],gain[width];
#ifdef RADOUR_RUST_ANALYSIS
    std::unique_ptr<RadourFft,decltype(&radour_fft_drop)> fft {nullptr,radour_fft_drop};
    unsigned rate=0;
#else
    struct Power {
        float low=std::numeric_limits<float>::max (),sum=0,high=0;
        void add (float sample) {
            require (std::isfinite (sample) && std::isfinite (sum+sample),"analysis_failed");
            low=std::min (low,sample);
            high=std::max (high,sample);
            sum+=sample;
        }
    };
    float hann[width], input[width], output[width];
    Power points[bins];
    fftwf_plan plan;
    int windows=0;
#endif
    int64_t budget;
    const std::chrono::steady_clock::time_point deadline;

    explicit SelectionFFT (int sr) : budget (int64_t (sr)*300),deadline (std::chrono::steady_clock::now ()+12s) {
#ifdef RADOUR_RUST_ANALYSIS
        rate=sr;
#else
        double sum=0;
        for (int i=0;i<width;++i) {
            hann[i]=.5f-.5f*static_cast<float> (cos (2.f*M_PI*i/width));
            sum+=hann[i];
        }
        for (auto& v:hann) v*=2./sum;
        PBD::Mutex::Lock lock (ARDOUR::fft_planner_lock);
        // Same R2HC layout as GTK. Don't remeasure FFT algorithms on demand.
        plan=fftwf_plan_r2r_1d (width,input,output,FFTW_R2HC,FFTW_ESTIMATE);
        require (plan,"analysis_failed");
#endif
    }
    SelectionFFT (SelectionFFT const&)=delete;
#ifndef RADOUR_RUST_ANALYSIS
    ~SelectionFFT () {
        PBD::Mutex::Lock lock (ARDOUR::fft_planner_lock);
        fftwf_destroy_plan (plan);
    }
#endif
    template<class Read>
    void consume (samplepos_t start,samplecnt_t length,unsigned channels,Read read) {
        require (channels>0 && channels<=32 && length>0 && length<=budget/channels,"analysis_limit");
        budget-=length*channels;
#ifdef RADOUR_RUST_ANALYSIS
        if (!fft) fft.reset (radour_fft_begin (rate,channels));
        require (bool (fft),"analysis_failed");
#endif
        for (unsigned c=0;c<channels;++c) {
            for (samplecnt_t x=0;x<length;) {
                require (std::chrono::steady_clock::now ()<deadline,"analysis_limit");
                const auto n=std::min<samplecnt_t> (width,length-x);
                // read_at mixes fades over existing lower layers. Even when
                // the FFT pads the last window, each isolated read needs a
                // silent destination, including full windows after the first.
                std::fill_n (data,width,0.f);
                require (read (data,mix,gain,start+x,n,c)==n,"analysis_failed");
#ifdef RADOUR_RUST_ANALYSIS
                require (radour_fft_push (fft.get (),c,data,n),"analysis_failed");
#else
                for (int i=0;i<width;++i) input[i]=data[i]*hann[i];
                fftwf_execute (plan);
                points[0].add (output[0]*output[0]);
                for (int i=1;i<bins;++i)
                    points[i].add (output[i]*output[i]+output[width-i]*output[width-i]);
                ++windows;
#endif
                x+=n;
            }
        }
#ifdef RADOUR_RUST_ANALYSIS
        require (radour_fft_end_range (fft.get ()),"analysis_failed");
#endif
    }
#ifndef RADOUR_RUST_ANALYSIS
    static int deci (float p) {
        return p>1e-20f ? int (std::lround (100.f*log10f (p))) : -2000;
    }
#endif
    Json finish (std::string const& track,std::string const& region,std::string const& name) {
        Json avg=Json::array (),lo=Json::array (),hi=Json::array ();
#ifdef RADOUR_RUST_ANALYSIS
        auto const result=radour_fft_row (fft.get ());
        require (result.windows && result.bins==bins && result.mean && result.low && result.high,"analysis_failed");
        auto const windows=result.windows;
        for (int i=0;i<bins;++i) {
            avg.push_back (result.mean[i]);
            lo.push_back (result.low[i]);
            hi.push_back (result.high[i]);
        }
        fft.reset ();
#else
        require (windows>0,"analysis_failed");
        for (auto& p:points) {
            avg.push_back (deci (p.sum/windows));
            lo.push_back (deci (p.low));
            hi.push_back (deci (p.high));
            p=Power{};
        }
#endif
        Json row={{"track",track},{"region",region},{"name",name},{"windows",windows}};
        row["mean"]=std::move (avg);
        row["min"]=std::move (lo);
        row["max"]=std::move (hi);
#ifndef RADOUR_RUST_ANALYSIS
        windows=0;
#endif
        return row;
    }
};

#include "selection_loudness.inc.h"

Json analyze_selection (Json const& a,uint64_t revision,bool loudness) {
    require (!capture && requested_scene<0 && stopped () && !audition,"stop_first");
    require (a.is_object () && a.contains ("regions") && a["regions"].is_array () &&
             a.contains ("ranges") && a["ranges"].is_array () &&
             a["regions"].empty ()!=a["ranges"].empty () && a["regions"].size ()<=8 &&
             a["ranges"].size ()<=32,"clip_bounds");
    auto ids=lane_ids (a);
    require (ids.size ()<=8,"analysis_limit");
    size_t count=0;
    auto lanes=audio_lanes (ids,count);
    auto sr=session.sample_rate ();
    auto fft=loudness ? nullptr : std::make_unique<SelectionFFT> (sr);
    SelectionLoudness meter (sr,a.value ("graphs",false));
    Json report={{"revision",revision},{"rate",sr},{"rows",Json::array ()}};
    if (fft) {
        report["size"]=SelectionFFT::width;
#ifdef RADOUR_RUST_ANALYSIS
        report["analyzer"]="radour";
#else
        report["analyzer"]="ardour";
#endif
    }
    auto& rows=report["rows"];
    if (a["regions"].empty ()) {
        auto spans=selection_spans (a);
        require (!loudness || lanes.size ()*spans.size ()<=8,"analysis_limit");
        samplepos_t previous=0;
        for (auto const& range:spans) {
            require (range.first>=previous && range.second<=session.current_end_sample (),"clip_bounds");
            previous=range.second;
        }
        for (auto const& lane:lanes) {
            auto pl=std::dynamic_pointer_cast<AudioPlaylist> (lane->playlist ());
            require (bool (pl),"invalid_track");
            for (auto const& span:spans) {
                if (loudness) {
                    rows.push_back (meter.read (session,lane->id ().to_s (),"",span.first,span.second-span.first,
                        lane->n_inputs ().n_audio (),[&] (AnalysisGraph& ag, [[maybe_unused]] auto const& observe) {
                            std::list<TimelineRange> times {TimelineRange (Temporal::timepos_t (span.first),
                                Temporal::timepos_t (span.second),0)};
#ifdef RADOUR_RUST_ANALYSIS
                            ag.observe_range (lane, pl, times, observe);
#else
                            ag.analyze_range (lane, pl, times);
#endif
                        }));
                    continue;
                }
                fft->consume (span.first,span.second-span.first,lane->n_inputs ().n_audio (),
                    [&] (Sample* buf,Sample* mix,float* gain,samplepos_t pos,samplecnt_t n,unsigned c) {
                        return pl->read (buf,mix,gain,Temporal::timepos_t (pos),Temporal::timecnt_t (n),c).samples ();
                    });
            }
            if (fft) rows.push_back (fft->finish (lane->id ().to_s (),"",lane->name ()));
        }
    } else {
        auto selected=lane_ids (a,"regions");
        std::set<std::string> wanted (selected.begin (),selected.end ());
        require (selected.size ()==wanted.size (),"unknown_region");
        for (auto const& lane:lanes) {
            auto list=lane->playlist ()->region_list ();
            auto before=wanted.size ();
            for (auto const& item:*list) {
                if (!wanted.erase (item->id ().to_s ())) continue;
                auto r=std::dynamic_pointer_cast<AudioRegion> (item);
                require (r && !r->whole_file (),"invalid_region");
                if (loudness) {
                    rows.push_back (meter.read (session,lane->id ().to_s (),r->id ().to_s (),r->position_sample (),
                        r->length_samples (),r->n_channels (),[&] (AnalysisGraph& ag, [[maybe_unused]] auto const& observe) {
#ifdef RADOUR_RUST_ANALYSIS
                            ag.observe_region (r.get (), false, nullptr, observe);
#else
                            ag.analyze_region (r);
#endif
                        }));
                    continue;
                }
                fft->consume (r->position_sample (),r->length_samples (),r->n_channels (),
                    [&] (Sample* buf,Sample* mix,float* gain,samplepos_t pos,samplecnt_t n,unsigned c) {
                        return r->read_at (buf,mix,gain,pos,n,c);
                    });
                rows.push_back (fft->finish (lane->id ().to_s (),r->id ().to_s (),r->name ()));
            }
            require (wanted.size ()<before,"unknown_region");
        }
        require (wanted.empty (),"unknown_region");
    }
    return report;
}
