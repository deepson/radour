// SPDX-License-Identifier: GPL-3.0-or-later
// METER-02. Selection analysis follows Editor::loudness_analyze_{region,range}_selection.
// Ardour 9.8 (GPL-2.0-or-later), Paul Davis, Robin Gareus and Ardour contributors.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor.cc#L1726-L1818

struct SelectionLoudness {
    int64_t budget;
    const std::chrono::steady_clock::time_point deadline;

    bool graphs;
    SelectionLoudness (int sr,bool g) : budget (int64_t (sr)*300),deadline (std::chrono::steady_clock::now ()+12s),graphs (g) {}

    Json encode (ExportAnalysis const& p) const {
        require (p.width==800 && p.spectrum.size ()==p.width &&
                 p.n_channels>0 && p.n_channels<=2,"analysis_failed");
        auto db=[] (float v) {return v>0.f && std::isfinite (v) ? Json (accurate_coefficient_to_dB (v)) : Json (nullptr);};
        auto lu=[&] (float v) {return p.have_loudness && std::isfinite (v) && v>-200.f ? Json (v) : Json (nullptr);};
        Json row={{"sample_dbfs",db (p.peak)},{"true_dbtp",p.have_dbtp ? db (p.truepeak) : Json (nullptr)},
            {"integrated_lufs",lu (p.integrated_loudness)},{"short_lufs",lu (p.max_loudness_short)},
            {"momentary_lufs",lu (p.max_loudness_momentary)},{"range_lu",lu (p.loudness_range)},
            {"freq_y",p.freq},{"analyzed",p.n_samples},{"channels",p.n_channels}};
        if (!graphs) { row.erase ("freq_y"); return row; }
        row["peaks"]=Json::array ();
        row["overs"]=Json::array ();
        if (p.have_loudness) row["histogram"]=p.loudness_hist;
        else row["histogram"]=Json::array ();
        // Preserve the original signed peak pairs, including over-range samples.
        for (unsigned c=0;c<p.n_channels;++c) {
            require (p.peaks[c].size ()==p.width,"analysis_failed");
            Json pairs=Json::array ();
            for (auto v:p.peaks[c]) pairs.push_back (Json::array ({v.min,v.max}));
            row["peaks"].push_back (std::move (pairs));
            Json overs=Json::array ();
            for (auto x:p.truepeakpos[c]) if (x>=0 && size_t (x)<p.width) overs.push_back (x);
            row["overs"].push_back (std::move (overs));
        }
        // Fixed-size hex payload keeps even eight stereo tabs below MAX_REPLY.
        static constexpr char hex[]="0123456789abcdef";
        std::string raster;
        raster.resize (2*p.width*200);
        for (size_t x=0;x<p.width;++x) {
            require (p.spectrum[x].size ()==200,"analysis_failed");
            for (size_t y=0;y<200;++y) {
                const auto n=std::lround (255*std::clamp (p.spectrum[x][y],0.f,1.f));
                const auto i=2*(x+y*p.width);
                raster[i]=hex[(n>>4)&15];
                raster[i+1]=hex[n&15];
            }
        }
        row["spectrum_hex"]=std::move (raster);
        return row;
    }

    // One instance per tab: multiple regions may legitimately have the same name.
    template<class Analyze>
    Json read (Session& session,std::string const& track,std::string const& region,
               samplepos_t start,samplecnt_t length,unsigned channels,Analyze analyze) {
        require (channels==1 || channels==2,"analysis_channels");
        require (length>0 && length<=budget/channels,"analysis_limit");
        budget-=length*channels;
        AnalysisGraph ag (&session);
        ag.set_total_samples (length);
        samplecnt_t last=0;
        PBD::ScopedConnection c;
        ag.Progress.connect_same_thread (c,[&] (samplecnt_t done,samplecnt_t) {
            if (done<=last || std::chrono::steady_clock::now ()>=deadline) ag.cancel ();
            last=done;
        });
#ifdef RADOUR_RUST_ANALYSIS
        SelectionMeter rust (session.sample_rate (), channels, length);
        require (rust.valid (), "analysis_failed");
        AnalysisGraph::SampleObserver observe = [&] (Sample const* samples, samplecnt_t n, uint32_t channel) {
            require (rust.push (samples, n, channel), "analysis_failed");
        };
        analyze (ag,observe);
        auto const fallback = rust.finish ();
        require (!std::isnan (fallback.integrated) && !std::isnan (fallback.true_peak) && !std::isnan (fallback.range_lu), "analysis_failed");
#else
        analyze (ag,nullptr);
#endif
        require (!ag.canceled () && last==length && ag.results ().size ()==1,"analysis_failed");
        auto const& entry=*ag.results ().begin ();
        require (entry.second && entry.second->n_samples==length,"analysis_failed");
        auto row=encode (*entry.second);
        row["integrated_source"] = row["integrated_lufs"].is_null () ? Json (nullptr) : Json ("ardour");
        row["true_peak_source"] = row["true_dbtp"].is_null () ? Json (nullptr) : Json ("ardour");
        row["range_source"] = row["range_lu"].is_null () ? Json (nullptr) : Json ("ardour");
#ifdef RADOUR_RUST_ANALYSIS
        // Ardour's Vamp histogram deliberately needs 50 gated observations.
        // Leave its existing answers untouched. A short spoken line may still
        // contain valid integrated windows of at least 400 ms.
        if (row["integrated_lufs"].is_null () && std::isfinite (fallback.integrated)) {
            row["integrated_lufs"] = fallback.integrated;
            row["integrated_source"] = "radour";
        }
        // Vamp returns 0 for an empty short-term histogram as well as a
        // steady signal. It needs twenty observations, each ten 50 ms
        // fragments apart. Padding can contribute a spurious last one.
        // If a nonzero result exists on a long selection, keep it even
        // when its observations are outside the 540 exported bins.
        auto const enough = length >= 200 * (session.sample_rate () / 20);
        int visible = 0;
        if (entry.second->have_loudness) {
            for (auto v : entry.second->loudness_hist) visible += v;
        }
        if (!enough || row["range_lu"].is_null () ||
            (row["range_lu"] == 0. && visible < 20)) {
            bool const measured = std::isfinite (fallback.range_lu);
            row["range_lu"] = measured ? Json (fallback.range_lu) : Json (nullptr);
            row["range_source"] = measured ? Json ("radour") : Json (nullptr);
        }
        // Older host libraries may not flush the last few frames.
        // A true peak below the sampled peak is impossible. Retain all
        // consistent native results, including normal, fully gated clips.
        if (std::isfinite (fallback.true_peak) &&
            (row["true_dbtp"].is_null () ||
             (row["sample_dbfs"].is_number () &&
              row["true_dbtp"].get<double> () < row["sample_dbfs"].get<double> ()))) {
            auto const sample=row["sample_dbfs"].is_number () ? row["sample_dbfs"].get<double> () : fallback.true_peak;
            row["true_dbtp"] = std::max (sample,fallback.true_peak);
            row["true_peak_source"] = "radour";
        }
#endif
        row["track"]=track;
        row["region"]=region;
        row["name"]=entry.first;
        row["start"]=start;
        row["end"]=start+length;
        return row;
    }
};
