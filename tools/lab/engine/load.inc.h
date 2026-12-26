// SPDX-License-Identifier: GPL-3.0-or-later
// Native DSP timings, see gtk2_ardour/plugin_dspload_window.cc and
// libs/ardour/session_process.cc at 22ed8656c2533e325322ff11831448e5123e0d4b.
// PluginInsert::get_stats explicitly may not race TimingStats::update.
// SendFeedback runs at the end of Session::process, after graph completion.
// All ownership, list building and JSON stay on the engine owner thread.
struct LoadPacket {
    struct Entry {
        std::shared_ptr<PluginInsert> plugin;
        PBD::microseconds_t low = 0, high = 0;
        double mean = 0, deviation = 0;
        bool valid = false;
    };
    enum Stage {Idle, Requested, Reading, Complete};
    static_assert (std::atomic<Stage>::is_always_lock_free, "feedback needs lock-free flags");
    std::vector<Entry> rows;
    std::atomic<Stage> stage {Idle};
    size_t cursor = 0;
    bool reset = false;
    void sample () noexcept {
        if (stage.load (std::memory_order_relaxed) != Requested) return;
        auto expected = Requested;
        if (!stage.compare_exchange_strong (expected,Reading,std::memory_order_acquire)) return;
        // Only the callback advances the cursor. read() waits for publication
        // before touching any value. No route lookups or processor locks.
        size_t end = std::min (cursor + 32, rows.size ());
        while (cursor < end) {
            auto& row = rows[cursor++];
            row.valid = row.plugin->get_stats (row.low, row.high, row.mean, row.deviation);
        }
        stage.store (cursor == rows.size () ? Complete : Requested,std::memory_order_release);
    }
};
LoadPacket load_packet;
bool load_attached = false;
bool load_started = false;
PBD::ScopedConnection load_signal;
bool end_load_sample () {
    if (load_attached) {
        load_signal.disconnect ();
        load_attached = false;
    }
    // A copy of the slot may still run. Claim the idle state before releasing
    // references. If the callback is inside get_stats(), poll once more.
    auto expected = LoadPacket::Requested;
    if (!load_packet.stage.compare_exchange_strong (expected,LoadPacket::Idle) && expected == LoadPacket::Reading)
        return false;
    load_packet.stage.store (LoadPacket::Idle,std::memory_order_release);
    load_packet.rows.clear ();
    return true;
}
void close_load_meter () {
    if (!load_started) return;
    load_signal.disconnect ();
    // Teardown only: wait for any copied signal functor to return. Taking
    // this lock during polling could cause a missed process deadline.
    PBD::Mutex::Lock lock (session.engine ().process_lock ());
    load_packet.stage.store (LoadPacket::Idle);
}

Json plugin_load (Json const& a) {
    if (a.is_null ()) {
        if (!end_load_sample ()) return {{"pending",true}};
        return nullptr;
    }
    require (a.is_object () && a.contains ("clear") && a["clear"].is_string (), "invalid_load");
    if (delivery || capture || !session.engine ().running ()) {
        if (!end_load_sample ()) return {{"pending",true}};
        return {{"paused",true}};
    }
    auto state = load_packet.stage.load (std::memory_order_acquire);
    if (!load_attached && state != LoadPacket::Idle) {
        if (!end_load_sample ()) return {{"pending",true}};
        state = LoadPacket::Idle;
    }
    if (state != LoadPacket::Idle) {
        if (state != LoadPacket::Complete) return {{"pending",true}};
        Json rows = Json::array ();
        for (auto const& entry : load_packet.rows) {
            Json values = nullptr;
            if (entry.valid && entry.low >= 0 && entry.high >= entry.low &&
                std::isfinite (entry.mean) && std::isfinite (entry.deviation)) {
                values = Json::array ({entry.low, entry.high, entry.mean, entry.deviation});
            }
            rows.push_back ({{"slot",entry.plugin->id ().to_s ()},{"us",std::move (values)}});
        }
        bool reset = load_packet.reset;
        load_packet.rows.clear ();
        load_packet.stage.store (LoadPacket::Idle,std::memory_order_release);
        return {{"cycle_us",session.engine ().usecs_per_cycle ()},{"rows",std::move (rows)},{"reset",reset}};
    }

    auto clear = a["clear"].get<std::string> ();
    load_packet.rows.clear ();
    load_packet.cursor = 0;
    load_packet.reset = false;
    auto routes = session.get_routes ();
    for (auto const& route : *routes) {
        if (route->is_monitor () || route->is_auditioner ()) continue;
        for (auto const& p : visible_chain (route)) {
            auto plug = std::dynamic_pointer_cast<PluginInsert> (p);
            if (!plug || !plug->provides_stats ()) continue;
            require (load_packet.rows.size () < 1024, "load_size");
            load_packet.rows.push_back ({plug});
        }
    }
    if (!clear.empty ()) {
        for (auto const& row : load_packet.rows) {
            if (clear == "*" || row.plugin->id ().to_s () == clear) {
                row.plugin->clear_stats ();
                load_packet.reset = true;
            }
        }
        require (load_packet.reset || clear == "*", "load_slot");
    }
    if (!load_attached) {
        // Trivially copyable single pointer, including PBD's slot copy.
        Session::SendFeedback.connect_same_thread (load_signal,[this] {load_packet.sample ();});
        load_started = load_attached = true;
    }
    load_packet.stage.store (LoadPacket::Requested,std::memory_order_release);
    return {{"pending",true}};
}
