// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from Ardour 22ed8656c2533e325322ff11831448e5123e0d4b,
// gtk2_ardour/plugin_eq_gui.cc (PluginEqGui::run_impulse_analysis,
// signal_collect_callback, draw_signal) and gtk2_ardour/fft.cc.
// Copyright (C) 2008-2009 Sampo Savolainen, 2008-2011 Carl Hetherington,
// 2008-2017 Paul Davis, 2009-2011 David Robillard, 2014-2019 Robin Gareus,
// 2016 Julien "_FrnchFrgg_" RIVAUD and Ardour contributors.
// HOST-04. One visible measurement per Surface. Only a separate slave sees
// the unit impulse. Never substitute a theoretical transfer function for DSP.

struct ProbeFFT {
    static constexpr unsigned columns = 1024;
    unsigned const n;
    std::vector<float> x, y, window, db, phase;
    std::vector<unsigned> column;
    fftwf_plan plan;
    int count = 0;
    explicit ProbeFFT (unsigned size, double rate)
        : n (size), x (n), y (n), window (n), db (n/2), phase (n/2), column (n/2)
    {
        double f = 2000./rate;
        double k = (1-2*f)/(f*f);
        for (unsigned i=0; i<n; ++i) {
            // Periodic Hann normalized by its sum, as in GTKArdour::FFT.
            window[i]=(1-std::cos (2*M_PI*i/n))/n;
            if (i<n/2) column[i]=std::lround ((columns-1)*std::log1p (k*2*i/n)/std::log1p (k));
        }
        PBD::Mutex::Lock lock (ARDOUR::fft_planner_lock);
        plan=fftwf_plan_r2r_1d (n,x.data (),y.data (),FFTW_R2HC,FFTW_ESTIMATE);
        require (plan,"analysis_failed");
    }
    ProbeFFT (ProbeFFT const&)=delete;
    ~ProbeFFT () {
        PBD::Mutex::Lock lock (ARDOUR::fft_planner_lock);
        fftwf_destroy_plan (plan);
    }
    void reset () {
        count=0;
        std::fill (db.begin (),db.end (),0.f);
        std::fill (phase.begin (),phase.end (),0.f);
    }
    void add (const float* pcm, bool hann) {
        for (unsigned i=0; i<n; ++i) x[i]=hann ? pcm[i]*window[i] : pcm[i];
        fftwf_execute (plan);
        ++count;
        for (unsigned i=0; i<n/2; ++i) {
            float re=y[i], im=i ? y[n-i] : 0;
            float power=re*re+im*im;
            require (std::isfinite (power),"analysis_failed");
            db[i]+=power;
            if (!hann && power>=1e-16f) phase[i]+=std::atan2 (im,re)*180./M_PI;
        }
    }
    // Preserve the actual sampled abscissae at low frequencies. Equal
    // display columns at high frequencies get a mean in dB, not peak hold.
    Json line (bool angles) const {
        require (count>0,"analysis_failed");
        Json points=Json::array ();
        for (unsigned a=0,b=0; a<n/2; a=b) {
            double gain=0, angle=0;
            while (b<n/2 && column[b]==column[a]) {
                gain+=10*std::log10 (1e-30+db[b]/count);
                angle+=phase[b]/count;
                ++b;
            }
            Json v=Json::array ({column[a],std::lround (gain*100/(b-a))});
            if (angles) v.push_back (std::lround (angle*10/(b-a)));
            points.push_back (std::move (v));
        }
        return points;
    }
};

// AnalysisDataGathered is emitted in a graph thread. Copy only preallocated
// samples. The thread owning Surface does both FFTs, conversion and JSON.
// A late signal from a previous insert can never publish into a new request.
struct ProbeTap {
    static constexpr unsigned frames=16384, channels=8;
    static constexpr uint64_t idle=0, writing=1, ready=2;
    static_assert (std::atomic<uint64_t>::is_always_lock_free, "probe needs lock-free flags");
    std::atomic<uint64_t> state {idle};
    unsigned inputs=0, outputs=0;
    uint64_t source=0;
    float samples[2][channels][frames];
    void collect (uint64_t token, BufferSet* in, BufferSet* out) noexcept {
        uint64_t armed=token;
        if (!state.compare_exchange_strong (armed,writing,std::memory_order_acquire)) return;
        inputs=in->count ().n_audio ();
        outputs=out->count ().n_audio ();
        if (inputs && outputs && inputs<=channels && outputs<=channels &&
            in->buffer_capacity (DataType::AUDIO)>=frames && out->buffer_capacity (DataType::AUDIO)>=frames) {
            for (unsigned i=0; i<inputs; ++i) std::memcpy (samples[0][i],in->get_audio (i).data (),sizeof samples[0][i]);
            for (unsigned i=0; i<outputs; ++i) std::memcpy (samples[1][i],out->get_audio (i).data (),sizeof samples[1][i]);
        } else inputs=outputs=0;
        source=token;
        state.store (ready,std::memory_order_release);
    }
    void cancel (uint64_t token) {
        if (token>ready) state.compare_exchange_strong (token,idle);
    }
};

struct ProbePlugin {
    static constexpr unsigned frames=8192;
    std::shared_ptr<PluginInsert> const insert;
    std::shared_ptr<Plugin> instance;
    ProbeFFT impulse, spectrum;
    BufferSet buffers;
    std::vector<float> response;
    uint32_t block=0;
    explicit ProbePlugin (std::shared_ptr<PluginInsert> const& fx,double rate)
        : insert (fx), impulse (frames,rate), spectrum (ProbeTap::frames,rate) {
        instance=insert->get_impulse_analysis_plugin ();
        require (instance!=nullptr,"analysis_failed");
        instance->activate ();
    }
    ~ProbePlugin () {
        instance->deactivate ();
        instance->drop_references ();
    }
    // Never steal buffers already installed by the loader on this thread.
    struct Scratch {
        ProcessThread thread;
        bool own=!ProcessThread::have_thread_buffers ();
        Scratch () { if (own) thread.get_buffers (); }
        ~Scratch () { if (own) thread.drop_buffers (); }
    };
    void measure (Json& result, uint32_t size) {
        Scratch scratch;
        auto ins=instance->input_streams (), outs=instance->output_streams ();
        unsigned ni=ins.n_audio (), no=outs.n_audio ();
        auto latency=insert->effective_latency ();
        require (ni && no && ni<=8 && no<=8 && latency>=0 && latency<=48000 && size>0 && size<=8192,"analysis_layout");
        if (size!=block) {
            instance->set_block_size (size);
            block=size;
        }
        auto both=ins+outs;
        buffers.ensure_buffers (both,block);
        buffers.set_count (both);
        response.resize (frames*no);
        ChanMapping in_map (ins),out_map (outs);
        out_map.offset_to (DataType::AUDIO,ni);
        out_map.offset_to (DataType::MIDI,ins.n_midi ());
        const unsigned total=frames+latency;
        for (unsigned pos=0; pos<total; pos+=block) {
            unsigned samples=std::min (total-pos,block);
            for (unsigned i=0; i<ni+no; ++i) {
                auto p=buffers.get_audio (i).data ();
                std::fill_n (p,samples,0.f);
                if (pos==0 && i<ni) p[0]=1.f;
            }
            for (unsigned i=0; i<both.n_midi (); ++i) buffers.get_midi (i).clear ();
            require (!instance->connect_and_run (buffers,pos,pos+samples,1.,in_map,out_map,samples,0),"analysis_failed");
            if (pos+samples<=latency) continue;
            const unsigned start=std::max<unsigned> (pos,latency);
            for (unsigned i=0; i<no; ++i) {
                std::copy_n (buffers.get_audio (ni+i).data ()+(start-pos),pos+samples-start,
                             response.data ()+i*frames+(start-latency));
            }
        }
        impulse.reset ();
        for (unsigned i=0; i<no; ++i) impulse.add (response.data ()+i*frames,false);
        result["impulse"]=impulse.line (true);
        result["latency"]=latency;
    }
};

std::unique_ptr<ProbePlugin> probe_plugin;
std::unique_ptr<ProbeTap> probe_tap;
PBD::ScopedConnection probe_connection;
uint64_t probe_token=ProbeTap::ready;
bool probe_connected=false;

void stop_probe_stream () {
    if (!probe_connected) return;
    probe_connection.disconnect ();
    probe_tap->cancel (probe_token);
    probe_connected=false;
}
void close_probe () {
    stop_probe_stream ();
    probe_plugin.reset ();
}
void destroy_probe () {
    close_probe ();
    // Teardown only. Let an in-flight signal complete before freeing its tap.
    if (probe_tap) {
        PBD::Mutex::Lock lock (session.engine ().process_lock ());
    }
}

void probe_stream (Json& result) {
    auto& p=*probe_plugin;
    auto& fx=*p.insert;
    require (fx.input_streams ().n_audio ()<=ProbeTap::channels &&
             fx.output_streams ().n_audio ()<=ProbeTap::channels,"analysis_layout");
    if (!probe_tap) probe_tap=std::make_unique<ProbeTap> ();
    auto tap=probe_tap.get ();
    if (!probe_connected) {
        auto token=++probe_token;
        fx.AnalysisDataGathered.connect_same_thread (probe_connection,
            [tap,token] (BufferSet* in,BufferSet* out) {tap->collect (token,in,out);});
        probe_connected=true;
    }
    auto state=tap->state.load (std::memory_order_acquire);
    if (state==ProbeTap::writing) return;
    if (state==ProbeTap::ready && tap->source==probe_token && tap->inputs && tap->outputs) {
        auto& fft=p.spectrum;
        fft.reset ();
        for (unsigned c=0; c<tap->inputs; ++c) fft.add (tap->samples[0][c],true);
        result["input"]=fft.line (false);
        fft.reset ();
        for (unsigned c=0; c<tap->outputs; ++c) fft.add (tap->samples[1][c],true);
        result["output"]=fft.line (false);
    }
    if (state!=probe_token) tap->state.store (probe_token,std::memory_order_release);
    // Nonblocking. Repeated requests while the previous window is still
    // pending are ignored by PluginInsert (including internal latency).
    fx.collect_signal_for_analysis (ProbeTap::frames);
}

Json plugin_response (Json const& a) {
    if (a.is_null ()) {close_probe ();return nullptr;}
    require (a.is_object () && a.contains ("route") && a.at ("route").is_string () &&
             a.contains ("slot") && a.at ("slot").is_string () &&
             a.contains ("signal") && a.at ("signal").is_boolean ());
    if (delivery || capture || fader_pass || !session.engine ().running ()) {
        stop_probe_stream ();
        return {{"paused",true}};
    }
    auto routes=session.get_routes ();
    for (auto const& r:*routes) {
        if (r->is_monitor () || r->is_auditioner () || a.at ("route")!=r->id ().to_s ()) continue;
        auto fx=find_effect (r,a.at ("slot").get<std::string> ());
        auto plug=fx->plugin ();
        require (plug->get_info ()->type==ARDOUR::LV2 && admitted_insert (plug->unique_id ()),"analysis_layout");
        const auto rate=session.sample_rate ();
        if (!probe_plugin || probe_plugin->insert!=fx) {
            close_probe ();
            probe_plugin=std::make_unique<ProbePlugin> (fx,rate);
        }
        Json result {{"rate",rate},{"enabled",fx->enabled ()}};
        probe_plugin->measure (result,session.get_block_size ());
        if (a.at ("signal").get<bool> () && fx->enabled ()) probe_stream (result);
        else stop_probe_stream ();
        return result;
    }
    close_probe ();
    throw Rejected {"unknown_route"};
}
