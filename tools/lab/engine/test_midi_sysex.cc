// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK probe for MIDI-07. Only fixed non-commercial test messages.
// No automatic connections, device commands or user-supplied payloads.
#include <jack/jack.h>
#include <jack/midiport.h>
#include <array>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <unistd.h>

namespace {
jack_port_t *source,*monitor;
struct Packet {
    size_t size;
    uint8_t bytes[256];
};
constexpr Packet test_message (unsigned tag,unsigned size) {
    Packet p {size,{0xf0,0x7d,uint8_t (tag)}};
    for (unsigned i=3;i<size-1;++i) p.bytes[i]=(tag*17+i*11)&0x7f;
    p.bytes[size-1]=0xf7;
    return p;
}
constexpr Packet events[]={
    {3,{0x94,62,107}},test_message (1,7),{3,{0xb4,1,87}},
    test_message (2,47),{3,{0xe7,41,70}},test_message (3,107),
    test_message (4,251),{3,{0xf0,0x7d,0xf7}},{3,{0x84,62,39}}
};
std::atomic<bool> requested {false};
std::atomic<unsigned> count {0},sent {0};
struct Received {uint64_t time;Packet packet;};
std::array<Received,512> received;
uint64_t frame=0, start=0;

int process (jack_nframes_t n,void*) {
    auto output=jack_port_get_buffer (source,n);
    jack_midi_clear_buffer (output);
    if (requested.exchange (false)) start=frame+n;
    if (start) {
        uint64_t position=start;
        for (auto const& packet : events) {
            if (position>=frame && position<frame+n) {
                if (jack_midi_event_write (output,position-frame,packet.bytes,packet.size)) return 1;
                sent.fetch_add (1,std::memory_order_relaxed);
            }
            position+=3000;
        }
        if (position<frame+n) start=0;
    }
    auto input=jack_port_get_buffer (monitor,n);
    for (uint32_t j=0;j<jack_midi_get_event_count (input);++j) {
        jack_midi_event_t e;
        if (jack_midi_event_get (&e,input,j) || !e.size) return 1;
        if ((e.buffer[0]&0xf0)==0xb0 && e.size==3 && e.buffer[1]!=1) continue;
        unsigned index=count.load (std::memory_order_relaxed);
        if (index>=received.size () || e.size>sizeof (Packet::bytes)) return 1;
        auto& row=received[index];
        row.time=frame+e.time;
        row.packet.size=e.size;
        std::memcpy (row.packet.bytes,e.buffer,e.size);
        count.store (index+1,std::memory_order_release);
    }
    frame+=n;
    return 0;
}
}

int main () {
    auto root=std::getenv ("XDG_RUNTIME_DIR");
    if (!root || std::strcmp (root,"/test/runtime") || !access ("/dev/snd",F_OK)) return 1;
    auto c=jack_client_open ("Packet",JackNoStartServer,nullptr);
    if (!c || jack_get_sample_rate (c)!=48000) return 2;
    source=jack_port_register (c,"source",JACK_DEFAULT_MIDI_TYPE,JackPortIsOutput,0);
    monitor=jack_port_register (c,"monitor",JACK_DEFAULT_MIDI_TYPE,JackPortIsInput,0);
    if (!source || !monitor || jack_set_process_callback (c,process,nullptr) || jack_activate (c)) return 3;
    std::puts ("ready");
    std::fflush (stdout);
    for (;;) {
        int command=std::getchar ();
        if (command=='s') {
            requested.store (true);
        } else if (command=='p') {
            unsigned n=count.load (std::memory_order_acquire);
            std::printf ("[%u",sent.load ());
            for (unsigned j=0;j<n;++j) {
                auto const& e=received[j];
                std::printf (",[%llu",static_cast<unsigned long long> (e.time));
                for (size_t i=0;i<e.packet.size;++i) std::printf (",%u",unsigned (e.packet.bytes[i]));
                std::printf ("]");
            }
            std::puts ("]");
            std::fflush (stdout);
        } else {
            break;
        }
    }
    return jack_client_close (c);
}
