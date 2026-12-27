// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2019 Robin Gareus, 2010-2018 Paul Davis.
// Adapted from Ardour 22ed8656c2533e325322ff11831448e5123e0d4b,
// gtk2_ardour/virtual_keyboard_window.cc and gtk2_ardour/midi_tracer.cc.
// The GUI never calls a MidiPort. One owner writes to AsyncMIDIPort, one
// parser supplies a preallocated trace ring. Formatting stays off the graph.
static constexpr char const* virtual_port = "x-virtual-keyboard";
static constexpr char const* scene_port = "Scene out";
struct MidiJournal {
    struct Entry {
        samplecnt_t stamp;
        size_t length;
        uint8_t bytes[256];
    };
    static_assert (std::atomic<uint32_t>::is_always_lock_free, "MIDI trace requires lock-free indices");
    static constexpr unsigned capacity = 2048;
    // Match MIDI::Parser's initial message size. Keep the bounded copy
    // off the owner's stack and allocate only before the parser attaches.
    std::unique_ptr<Entry[]> slots=std::make_unique<Entry[]> (capacity);
    std::atomic<uint32_t> read {0}, write {0}, dropped {0};
    std::shared_ptr<MidiPort> port;
    std::shared_ptr<MIDI::Parser> parser;
    PBD::ScopedConnection connection;
    bool keys = false;
    void receive (MIDI::byte const* msg, size_t length, samplecnt_t stamp) noexcept {
        if (!msg || !length) return;
        auto at = write.load (std::memory_order_relaxed);
        if (at - read.load (std::memory_order_acquire) == capacity) {
            dropped.fetch_add (1,std::memory_order_relaxed);
            return;
        }
        auto& e = slots[at % capacity];
        e.stamp = stamp;
        e.length = length;
        std::memcpy (e.bytes,msg,std::min (sizeof (e.bytes),length));
        write.store (at+1,std::memory_order_release);
    }
    Json drain () {
        auto at = read.load (std::memory_order_relaxed);
        const auto count = std::min<uint32_t> (write.load (std::memory_order_acquire)-at,256);
        Json events = Json::array ();
        for (uint32_t i=0;i<count;++i) {
            auto const& e=slots[at++ % capacity];
            Json bytes=Json::array ();
            for (size_t j=0;j<std::min (sizeof (e.bytes),e.length);++j) bytes.push_back (e.bytes[j]);
            events.push_back (Json::array ({e.stamp,e.length,std::move (bytes)}));
        }
        read.store (at,std::memory_order_release);
        return {{"events",std::move (events)},{"dropped",dropped.exchange (0)}};
    }
} midi_journal;
void stop_journal () {
    if (midi_journal.port) {
        // MidiPort::set_trace changes the weak_ptr that cycle_start and
        // flush_buffers read. Change it only between process callbacks.
        {
            PBD::Mutex::Lock lock (session.engine ().process_lock ());
            midi_journal.port->set_trace (std::weak_ptr<MIDI::Parser> ());
        }
        midi_journal.connection.disconnect ();
        midi_journal.parser.reset ();
        midi_journal.port.reset ();
    }
    midi_journal.keys=false;
    midi_journal.read.store (midi_journal.write.load ());
    midi_journal.dropped.store (0);
}
Json trace_port (Json const& a) {
    if (a.is_null ()) {stop_journal (); return nullptr;}
    require (a.is_object () && a.contains ("route") && a["route"].is_string () &&
             a.contains ("input") && a["input"].is_boolean () &&
             a.contains ("channel") && a["channel"].is_number_unsigned (),"invalid_trace");
    if (delivery || capture) {
        stop_journal ();
        return {{"paused",true}};
    }
    std::shared_ptr<MidiPort> port;
    if (a["route"]!="") {
        auto routes=session.get_routes ();
        for (auto const& r:*routes) {
            if (r->is_monitor () || r->is_auditioner () || a["route"]!=r->id ().to_s ()) continue;
            bool input=a["input"].get<bool> ();
            if (a["channel"] >= (input?r->n_inputs ():r->n_outputs ()).n_midi ()) break;
            auto io=input?r->input ():r->output ();
            port=std::dynamic_pointer_cast<MidiPort> (io->ports ()->port (DataType::MIDI,a["channel"].get<uint32_t> ()));
            break;
        }
        if (!port) {
            stop_journal ();
            return {{"lost",true}};
        }
    }
    if (port != midi_journal.port || (!port && !midi_journal.keys)) {
        stop_journal ();
        if (port) {
            auto parser=std::make_shared<MIDI::Parser> ();
            parser->any.connect_same_thread (midi_journal.connection,[this] (MIDI::Parser&,MIDI::byte* p,size_t len,samplecnt_t stamp) {
                midi_journal.receive (p,len,stamp);
            });
            {
                PBD::Mutex::Lock lock (session.engine ().process_lock ());
                require (!port->trace_parser (),"trace_busy");
                port->set_trace (parser);
            }
            midi_journal.port=port;
            midi_journal.parser=parser;
        } else {
            midi_journal.keys=true;
        }
    }
    return midi_journal.drain ();
}
using KeyEvent=std::array<uint8_t,3>;
std::array<std::array<bool,128>,16> held {};
std::array<bool,16> sustain {};
bool holding_keys () const {
    for (size_t c=0;c<16;++c)
        if (sustain[c] || std::find (held[c].begin (),held[c].end (),true)!=held[c].end ()) return true;
    return false;
}
void keyboard_send (KeyEvent const& msg) {
    auto output=session.vkbd_output_port ();
    require (output && session.engine ().running (),"keyboard_offline");
    // All events are FIFO at the start of the next cycle, including fast
    // release + attack pairs. A later note-on must never precede its release.
    require (output->write (msg.data (),3,0)==3,"keyboard_full");
    if (midi_journal.keys) midi_journal.receive (msg.data (),3,session.engine ().sample_time ());
    auto c=msg[0]&15,kind=msg[0]&240;
    if (kind==0x80 || kind==0x90) held[c][msg[1]]=kind==0x90 && msg[2]!=0;
    if (kind==0xb0) {
        if (msg[1]==64) sustain[c]=msg[2]>=64;
        if (msg[1]==121) sustain[c]=false;
        if (msg[1]==123 || msg[1]==120) held[c].fill (false);
    }
}
Json play_keys (Json const& a) {
    require (a.is_array () && a.size ()<=128,"invalid_keys");
    std::vector<KeyEvent> batch;
    for (auto const& e:a) {
        require (e.is_array () && e.size ()==3 && e[0].is_number_unsigned () &&
                 e[1].is_number_unsigned () && e[2].is_number_unsigned () &&
                 e[0]<256 && e[1]<128 && e[2]<128,"invalid_keys");
        auto m=e.get<KeyEvent> ();
        auto op=m[0]&240;
        require (op==0x80 || op==0x90 || op==0xb0 || op==0xe0,"unsupported_key");
        if (delivery || (capture && !recording_midi ())) {
            require (op==0x80 || (op==0xb0 && !m[2] && (m[1]==64 || m[1]==123 || m[1]==121)) ||
                     (op==0xe0 && !m[1] && m[2]==64),"keyboard_paused");
        }
        batch.push_back (m);
    }
    for (auto const& e:batch) keyboard_send (e);
    return true;
}
// These two session-owned MIDI sources are not JACK clients. Keep their
// links in the session and in undo history, without changing monitoring.
void link_midi_source (std::shared_ptr<Route> const& target,uint32_t ch,bool scene,bool enable,uint64_t& revision) {
    require (requested_scene<0 && !capture && stopped () && target->n_inputs ().n_midi ()>ch,
             scene ? "invalid_scene_link" : "invalid_keyboard_link");
    auto src=scene ? session.scene_output_port () : session.vkbd_output_port ();
    require (bool (src),"invalid_port");
    auto dst=target->input ()->ports ()->port (DataType::MIDI,ch);
    bool before=dst->connected_to (src.get ());
    if (before==enable) return;
    edit ({[this,id=target->id (),ch,scene] (double v) {
        require (stopped () && !capture && !holding_keys (),"release_keys");
        auto target=session.route_by_id (id);
        auto src=scene ? session.scene_output_port () : session.vkbd_output_port ();
        require (src && target && ch<target->n_inputs ().n_midi (),"invalid_port");
        auto io=target->input ();
        auto dst=io->ports ()->port (DataType::MIDI,ch);
        if (dst->connected_to (src.get ())==bool (v)) return;
        auto name=scene ? scene_port : virtual_port;
        require ((v?io->connect (dst,name):io->disconnect (dst,name))==0,"patch_failed");
        owner.await ([&] {return dst->connected_to (src.get ())==bool (v);},"MIDI connection timeout");
        session.set_dirty ();
    },double (before),double (enable)},revision);
}
