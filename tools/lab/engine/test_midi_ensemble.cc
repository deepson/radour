// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK fixture for MIDI-01/02. No automatic connections.
// At 48 kHz and 120 bpm, one 1500-frame interval equals 120 MIDI ticks.
#include <jack/jack.h>
#include <jack/midiport.h>
#include <array>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <unistd.h>

namespace {
jack_port_t* sync_in;
jack_port_t* listen;
std::array<jack_port_t*,3> outputs;
struct Event {
    uint32_t step;
    unsigned port;
    uint8_t bytes[3];
    size_t size=3;
};
constexpr Event score[]={
    {0,0,{0x91,60,101}}, {1,1,{0x92,67,81}}, {2,2,{0x96,23,17}},
    {3,0,{0xb1,74,114}}, {4,1,{0xb2,74,31}}, {5,2,{0xb6,74,48}},
    {6,0,{0xe1,41,70}}, {7,1,{0xe2,28,49}}, {8,2,{0xe6,15,62}},
    {9,0,{0xd1,45},2}, {10,1,{0xd2,94},2}, {11,2,{0xd6,34},2},
    {12,0,{0xa1,60,73}}, {13,1,{0xa2,67,64}}, {14,2,{0xa6,23,39}},
    {16,0,{0x81,60,53}}, {17,1,{0x82,67,37}}, {18,2,{0x86,23,22}},
};
struct Received {uint64_t time;uint8_t status,one,two;};
std::array<Received,8192> received;
std::atomic<unsigned> count {0},sent {0};
std::atomic<bool> manual {false};
uint64_t frame=0, start=0;

int process (jack_nframes_t n,void*) {
    void* send[3];
    for (size_t j=0;j<3;++j) {
        send[j]=jack_port_get_buffer (outputs[j],n);
        jack_midi_clear_buffer (send[j]);
    }
    auto trigger=jack_port_get_buffer (sync_in,n);
    if (!start && manual.exchange (false)) start=frame+6000;
    if (!start) for (uint32_t j=0;j<jack_midi_get_event_count (trigger);++j) {
        jack_midi_event_t e;
        if (!jack_midi_event_get (&e,trigger,j) && e.size==3 && (e.buffer[0]&0xf0)==0x90 && e.buffer[2]) {
            start=frame+e.time+6000;
            break;
        }
    }
    if (start) for (auto const& e:score) {
        uint64_t position=start+e.step*1500;
        if (position>=frame && position<frame+n) {
            if (jack_midi_event_write (send[e.port],position-frame,e.bytes,e.size)) return 1;
            ++sent;
        }
    }
    auto input=jack_port_get_buffer (listen,n);
    for (uint32_t j=0;j<jack_midi_get_event_count (input);++j) {
        jack_midi_event_t e;
        if (jack_midi_event_get (&e,input,j) || e.size<2 || e.size>3) continue;
        unsigned index=count.load (std::memory_order_relaxed);
        if (index>=received.size ()) return 1;
        received[index]={frame+e.time,e.buffer[0],e.buffer[1],uint8_t (e.size==3 ? e.buffer[2] : 0)};
        count.store (index+1,std::memory_order_release);
    }
    frame+=n;
    return 0;
}
}

int main () {
    auto root=std::getenv ("XDG_RUNTIME_DIR");
    if (!root || std::strcmp (root,"/test/runtime") || !access ("/dev/snd",F_OK)) return 1;
    auto c=jack_client_open ("Trio",JackNoStartServer,nullptr);
    if (!c || jack_get_sample_rate (c)!=48000) return 2;
    sync_in=jack_port_register (c,"start",JACK_DEFAULT_MIDI_TYPE,JackPortIsInput,0);
    listen=jack_port_register (c,"monitor",JACK_DEFAULT_MIDI_TYPE,JackPortIsInput,0);
    for (size_t i=0;i<outputs.size ();++i) {
        const char* names[]={"lead","pad","ignore"};
        outputs[i]=jack_port_register (c,names[i],JACK_DEFAULT_MIDI_TYPE,JackPortIsOutput,0);
        if (!outputs[i]) return 3;
    }
    if (!sync_in || !listen || jack_set_process_callback (c,process,nullptr) || jack_activate (c)) return 4;
    std::puts ("ready");
    std::fflush (stdout);
    for (;;) {
        int command=std::getchar ();
        if (command=='s') {manual.store (true);continue;}
        if (command!='p') break;
        unsigned n=count.load (std::memory_order_acquire);
        std::printf ("[%u",sent.load ());
        for (unsigned j=0;j<n;++j) {
            auto const& e=received[j];
            std::printf (",[%llu,%u,%u,%u]",static_cast<unsigned long long> (e.time),e.status,e.one,e.two);
        }
        std::puts ("]");
        std::fflush (stdout);
    }
    return jack_client_close (c);
}
