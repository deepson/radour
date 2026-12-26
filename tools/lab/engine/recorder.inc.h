// SPDX-License-Identifier: GPL-3.0-or-later
// REC-01/03. Native physical input meters as in gtk2_ardour/recorder_ui.cc
// (C) 2020 Robin Gareus, Ardour 22ed8656c2533e325322ff11831448e5123e0d4b.
// A request copies only existing DPM/MPM values after PortManager::cycle_start.
// No live graph edits, device connections, allocations or locks
// on the feedback path. The owner retains meter ownership until publication.
// PipeWire sources that lack JackPortIsPhysical have no PortManager DPM.
// Meter only a previously connected, unmixed local track input. Match the
// existing handle under the process lock rather than holding a raw JACK port.
// Never request a buffer from a foreign client, mix or change connections.
struct LocalTaps {
    struct Tap {
        std::string name;
        std::shared_ptr<AudioPort> port;
        PortEngine::PortPtr handle;
        std::atomic<float> level {0}, peak {0};
        std::atomic<bool> reset {false};
    };
    static_assert (std::atomic<float>::is_always_lock_free, "meters need lock-free floats");
    static_assert (std::atomic<bool>::is_always_lock_free, "meters need lock-free flags");
    enum Phase {Idle, Armed, Reading};
    std::atomic<Phase> phase {Idle};
    std::array<Tap,32> list;
    size_t count = 0;
    float release = 1.f;
    void sample (AudioEngine& e) noexcept {
        auto expected=Armed;
        if (!phase.compare_exchange_strong (expected,Reading,std::memory_order_acquire)) return;
        auto frames=e.samples_per_cycle ();
        for (size_t i=0;i<count && frames;++i) {
            auto& tap=list[i];
            if (!tap.handle || tap.handle!=tap.port->port_handle ()) continue;
            auto data=static_cast<Sample const*> (e.port_engine ().get_buffer (tap.handle,frames));
            bool const clear=tap.reset.exchange (false,std::memory_order_relaxed);
            float prev=clear ? 0.f : tap.level.load (std::memory_order_relaxed);
            auto level=data ? ARDOUR::compute_peak (data,frames,prev<1.e-10f ? 0.f : prev*release) : 0.f;
            tap.level.store (level,std::memory_order_relaxed);
            tap.peak.store (clear ? level : std::max (level,tap.peak.load (std::memory_order_relaxed)),std::memory_order_relaxed);
        }
        phase.store (Armed,std::memory_order_release);
    }
    bool pause () {
        auto expected=Armed;
        return phase.compare_exchange_strong (expected,Idle) || expected==Idle;
    }
    void detach () {
        for (size_t i=0;i<count;++i) {
            list[i].port.reset ();
            list[i].handle.reset ();
        }
        count=0;
    }
} input_taps;
bool taps_changed=true;
uint64_t taps_generation=0;
std::chrono::steady_clock::time_point taps_next;
std::optional<samplecnt_t> recorder_space;
void refresh_taps () {
    auto now=std::chrono::steady_clock::now ();
    if (!taps_changed && now<taps_next) return;
    // RemainInfoBox in gtk2_ardour/rec_info_box.cc uses the native format
    // and the sum of available session volumes. Keep statvfs off the RT path.
    if (!capture && (taps_changed || now>=taps_next)) {
        session.refresh_disk_space ();
        recorder_space=session.available_capture_duration ();
    }
    auto& taps=input_taps;
    std::map<std::string,std::shared_ptr<AudioPort>> wanted;
    auto available=physical (true);
    if (!available.empty ()) {
        auto native=session.engine ().audio_input_ports ();
        std::set<std::string> virtuals;
        for (auto const& name:available)
            if (!native.count (name)) virtuals.insert (name);
        auto current=session.get_tracks ();
        if (!virtuals.empty ()) for (auto const& t:*current) {
            for (uint32_t i=0;i<t->n_inputs ().n_audio () && wanted.size ()<taps.list.size ();++i) {
                auto p=t->input ()->audio (i);
                std::vector<std::string> links;
                p->get_connections (links);
                if (links.size ()==1 && virtuals.count (links[0])) wanted.emplace (links[0],p);
            }
        }
    }
    if (!taps.pause ()) return;
    taps.release=std::pow (10.f,-float (session.engine ().samples_per_cycle ())/float (session.sample_rate ()));
    size_t i=0;
    for (auto const& pair:wanted) {
        auto& tap=taps.list[i++];
        if (tap.port==pair.second && tap.name==pair.first && tap.handle==pair.second->port_handle ()) continue;
        tap.name=pair.first;
        tap.port=pair.second;
        tap.handle=tap.port->port_handle ();
        tap.reset.store (true);
        tap.level.store (0);
        tap.peak.store (0);
    }
    while (taps.count>i) {
        auto& old=taps.list[--taps.count];
        old.port.reset ();
        old.handle.reset ();
    }
    taps.count=i;
    taps_changed=false;
    taps_next=now+std::chrono::seconds (1);
    if (i) taps.phase.store (LocalTaps::Armed,std::memory_order_release);
}
struct InputLevels {
    struct Entry {
        std::string name;
        PortManager::AudioPortMeter audio;
        PortManager::MIDIPortMeter midi;
        float level = 0, peak = 0;
        uint32_t mask = 0;
    };
    enum Phase {Idle, Request, Sampling, Ready};
    static_assert (std::atomic<Phase>::is_always_lock_free, "feedback needs lock-free flags");
    std::atomic<Phase> phase {Idle};
    std::vector<Entry> list;
    void sample () noexcept {
        if (phase.load (std::memory_order_relaxed)!=Request) return;
        auto phase_in=Request;
        if (!phase.compare_exchange_strong (phase_in, Sampling, std::memory_order_acquire)) return;
        for (auto& e:list) {
            if (e.audio) {
                e.level=e.audio->level;
                e.peak=e.audio->peak;
            } else {
                e.mask=0;
                for (int i=0;i<17;++i) if (e.midi->active (i)) e.mask|=1u<<i;
            }
        }
        phase.store (Ready, std::memory_order_release);
    }
};
InputLevels input_levels;
PBD::ScopedConnection input_signal;
bool inputs_attached=false, inputs_used=false;
void close_input_levels () {
    if (!inputs_used) return;
    input_signal.disconnect ();
    PBD::Mutex::Lock lock (session.engine ().process_lock ());
    input_levels.phase.store (InputLevels::Idle);
}
Json recorder_levels (Json const& reset,uint64_t revision) {
    auto& levels=input_levels;
    auto& engine=session.engine ();
    if (reset.is_null () || delivery || !engine.running ()) {
        if (inputs_attached) input_signal.disconnect ();
        inputs_attached=false;
        taps_changed=true;
        if (input_taps.pause ()) input_taps.detach ();
        auto expected=InputLevels::Request;
        if (levels.phase.compare_exchange_strong (expected,InputLevels::Idle) || expected!=InputLevels::Sampling) {
            levels.phase.store (InputLevels::Idle,std::memory_order_release);
            levels.list.clear ();
        }
        return nullptr;
    }
    require (reset.is_boolean (),"invalid_recorder");
    if (taps_generation!=revision) { taps_changed=true; taps_generation=revision; }
    refresh_taps ();
    if (reset.get<bool> ()) {
        engine.reset_input_meters ();
        for (size_t i=0;i<input_taps.count;++i) input_taps.list[i].reset.store (true);
    }
    auto phase=levels.phase.load (std::memory_order_acquire);
    if (phase==InputLevels::Request || phase==InputLevels::Sampling) return nullptr;

    Json result=nullptr;
    if (inputs_attached && phase==InputLevels::Ready && !reset.get<bool> ()) {
        result=Json::array ();
        for (size_t i=0;i<input_taps.count;++i) {
            auto& tap=input_taps.list[i];
            result.push_back (Json::array ({tap.name,tap.level.load (),tap.peak.load ()}));
        }
        for (auto const& entry:levels.list) {
            if (entry.audio) result.push_back (Json::array ({entry.name,entry.level,entry.peak}));
            else result.push_back (Json::array ({entry.name,entry.mask}));
        }
    }
    levels.phase.store (InputLevels::Idle,std::memory_order_release);
    levels.list.clear ();
    for (auto const& item:engine.audio_input_ports ()) {
        if (levels.list.size ()==64) break;
        if (item.second.meter && g_utf8_validate (item.first.c_str (),item.first.size (),nullptr))
            levels.list.push_back ({item.first,item.second.meter,{}});
    }
    for (auto const& item:engine.midi_input_ports ()) {
        if (levels.list.size ()==96) break;
        if (item.second.meter && g_utf8_validate (item.first.c_str (),item.first.size (),nullptr))
            levels.list.push_back ({item.first,{},item.second.meter});
    }
    if (!inputs_attached) {
        Session::SendFeedback.connect_same_thread (input_signal,[this] { input_taps.sample (session.engine ()); input_levels.sample (); });
        inputs_used=inputs_attached=true;
    }
    levels.phase.store (InputLevels::Request,std::memory_order_release);
    if (!result.is_array ()) return nullptr;
    return {{"levels",std::move (result)},{"samples",recorder_space ? Json (*recorder_space) : Json (nullptr)}};
}
