// SPDX-License-Identifier: GPL-3.0-or-later
// Included by voice.cc. Reuse the exact two actors and ACE insert of the A/B export test.
#pragma once
#include "ardour/audio_backend.h"
#include "ardour/port_engine_shared.h"

struct StoppedQueue : PortEngineSharedImpl {
    static size_t count (AudioEngine& e) {
        check (!e.running (), "queue inspection requires joined backend");
        auto* b = dynamic_cast<PortEngineSharedImpl*> (e.current_backend ().get ());
        check (!!b, "expected Dummy port backend");
        return (b->* &StoppedQueue::_port_connection_queue).size ();
    }
};

struct Closing {
    atomic<unsigned> key {0}, ret {0}, pad {0};
    atomic<unsigned> drop_key {~0u}, drop_ret {~0u}, drops {0};
    atomic<bool> bad {false};
};

// Neither the observer nor the test retains old Port objects across destruction.
static void edit_and_close (Session*& s, const string& name, const string& bits, bool overlap,
                            bool stop, bool negative, unsigned loops) {
    auto& e = s->engine ();
    const bool key = bits[0] == '1', ret = bits[1] == '1';
    const unsigned total = 2 * loops + 2;
    const unsigned phase = overlap ? total - 1 : 0;
    auto seen = make_shared<Closing> ();
    PBD::ScopedConnection edits, drop;
    weak_ptr<Port> old_key, old_ret;
    {
        GraphPorts p (*s);
        old_key = p.key;
        old_ret = p.ret;
        shared_ptr<Port> pad, sink;
        auto pair = [&] (bool invert) {
            connect_pair (p.lead, p.key, key != invert);
            connect_pair (p.ret, p.right, ret != invert);
        };
        {
            PBD::Mutex::Lock lock (e.process_lock ());
            if (p.lead->connected_to (p.key.get ()) != key) connect_pair (p.lead, p.key, key);
            if (p.ret->connected_to (p.right.get ()) != ret) connect_pair (p.ret, p.right, ret);
            if (overlap) {
                pad = e.register_output_port (DataType::AUDIO, "Scratch/out");
                sink = e.register_input_port (DataType::AUDIO, "Scratch/in");
                check (pad && sink, "scratch ports");
            }
        }
        cycles (e);
        check (p.state () == bits, "precondition");
        roll (*s);
        cycles (e);
        const weak_ptr<Port> lead (p.lead), right (p.right), extra (pad), input (sink);
        e.PortConnectedOrDisconnected.connect_same_thread (edits,
            [=] (weak_ptr<Port> a, const string&, weak_ptr<Port> b, const string&, bool on) {
                auto same = [] (const weak_ptr<Port>& x, const weak_ptr<Port>& y) {
                    return !x.owner_before (y) && !y.owner_before (x);
                };
                auto record = [&] (atomic<unsigned>& count, bool want) {
                    const auto n = count.fetch_add (1);
                    if (n < total && on != (n % 2 ? want : !want)) seen->bad = true;
                };
                if ((same (a, lead) && same (b, old_key)) || (same (b, lead) && same (a, old_key)))
                    record (seen->key, key);
                if ((same (a, old_ret) && same (b, right)) || (same (b, old_ret) && same (a, right)))
                    record (seen->ret, ret);
                if (overlap && same (a, extra) && same (b, input)) ++seen->pad;
            });
        Port::PortSignalDrop.connect_same_thread (drop, [seen] {
            seen->drop_key = seen->key.load ();
            seen->drop_ret = seen->ret.load ();
            ++seen->drops;
        });
        cycles (e);
        {
            PBD::Mutex::Lock lock (e.process_lock ());
            for (unsigned i = 0; i < loops; ++i) { pair (true); pair (false); }
            pair (true);
            if (overlap) {
                for (unsigned i = 0; i < 768; ++i)
                    check (!pad->connect (sink.get ()) && !pad->disconnect (sink.get ()), "scratch edit");
            }
            pair (false);
        }
        if (overlap) until (e, [&] { return seen->pad > 0; });
        auto inside = [&] { return seen->key == phase && seen->ret == phase && s->transport_rolling (); };
        check (inside () && p.state () == bits, "missed window before save");
        check (!s->save_state (name) && inside (), "save crossed window");
    }
    // No stop request, artificial cycle barrier or queue flush between save and destruction.
    delete s;
    s = nullptr;
    check (seen->drops == 1 && seen->drop_key == phase && seen->drop_ret == phase,
           "missed window at PortSignalDrop");
    check (!seen->bad && seen->key == total && seen->ret == total &&
           seen->pad == (overlap ? 1536u : 0u), "events before removal");
    check (old_key.expired () && old_ret.expired (), "old port still owned");
    check (e.running (), "engine halted on session removal");
    if (stop) {
        check (!e.stop (), "stop");
        auto count = StoppedQueue::count (e);
        check (negative || !count, "events survived stop");
        cout << "STOP " << name << " queue=" << count << endl;
    }
    cout << "CLOSE " << name << " want=" << bits << " phase=" << phase << "/" << total
         << " pad=" << seen->pad << " stop=" << stop << endl;
}

static void stress (Session*& s, const string& dir, int frames, bool negative) {
    auto& e = s->engine ();
    prepare (*s, frames);
    const auto period = e.samples_per_cycle ();
    const string states[] = {"00", "11", "01", "10"};
    // Cover each combination of key, return, close phase and backend lifetime once.
    for (unsigned i = 0; i < (negative ? 4u : 16u); ++i) {
        const string snap = "Edit" + to_string (i);
        const bool overlap = i & 1;
        const bool stop = i & 2;
        const string bits = states[(i + i / 4) % 4];
        edit_and_close (s, snap, bits, overlap, stop, negative, 8 + 4 * (i % 5));
        if (stop) check (!e.start (), "restart");
        check (e.running () && e.samples_per_cycle () == period, "backend after close");
        s = new Session (e, dir, snap);
        e.set_session (s);
        check (s->snap_name () == snap && s->sample_rate () == 48000, "reopen");
        GraphPorts p (*s);
        const auto initial = p.state ();
        check (!s->save_state ("First" + to_string (i)), "first save");
        cycles (e, 3);
        const auto warm = p.state ();
        const string expected = negative && overlap ?
            string (bits[0] == '1' ? "0" : "1") + (bits[1] == '1' ? "0" : "1") : bits;
        cout << "OPEN " << snap << " initial=" << initial << " warm=" << warm << " key=" << p.key->name () << endl;
        check (initial == expected && warm == expected, "restored graph");
        check (!s->save_state ("Readback" + to_string (i)), "readback save");
    }
}
