// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK client for test_live_ui.py --midi-return. It never connects
// any ports. Keep sample offsets, transpose by five, and send on channel 6.
#include <jack/jack.h>
#include <jack/midiport.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <unistd.h>

static jack_port_t *in, *out;

static int process (jack_nframes_t n, void*) {
    auto input=jack_port_get_buffer (in,n);
    auto output=jack_port_get_buffer (out,n);
    jack_midi_clear_buffer (output);
    auto count=jack_midi_get_event_count (input);
    for (uint32_t i=0;i<count;++i) {
        jack_midi_event_t e;
        if (jack_midi_event_get (&e,input,i) || e.size!=3) continue;
        auto event=e.buffer;
        if ((event[0]&15)!=0) continue;
        unsigned char data[3]={static_cast<unsigned char> (event[0]|5),event[1],event[2]};
        if ((event[0]==0x80 || event[0]==0x90) && data[1]<=122) data[1]+=5;
        else if (event[0]==0xb0 && data[1]==1) data[1]=74;
        else continue;
        if (jack_midi_event_write (output,e.time,data,3)) return 1;
    }
    return 0;
}

int main () {
    auto dir=std::getenv ("XDG_RUNTIME_DIR");
    if (!dir || std::strcmp (dir,"/test/runtime") || !access ("/dev/snd",F_OK)) return 1;
    auto c=jack_client_open ("Transpose",JackNoStartServer,nullptr);
    if (!c) return 2;
    in=jack_port_register (c,"from-keys",JACK_DEFAULT_MIDI_TYPE,JackPortIsInput,0);
    out=jack_port_register (c,"to-synth",JACK_DEFAULT_MIDI_TYPE,JackPortIsOutput,0);
    if (!in || !out || jack_set_process_callback (c,process,nullptr) || jack_activate (c)) return 3;
    std::puts ("ready");
    std::fflush (stdout);
    std::getchar ();
    return jack_client_close (c);
}
