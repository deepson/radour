// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK loop. Fixed delay independent of the graph quantum.
// No automatic connections, hardware or input files.
#include <jack/jack.h>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <unistd.h>

static jack_port_t *in,*back,*tick;
static std::atomic<bool> quiet {false};

static int process (jack_nframes_t n,void*) {
    static float delay[317] {};
    static unsigned cursor=0,clock=0;
    auto a=static_cast<float const*> (jack_port_get_buffer (in,n));
    auto b=static_cast<float*> (jack_port_get_buffer (back,n));
    auto pulse=static_cast<float*> (jack_port_get_buffer (tick,n));
    bool mute=quiet.load ();
    for (jack_nframes_t i=0;i<n;++i) {
        b[i]=mute ? 0.f : delay[cursor]*.5f;
        delay[cursor]=a[i];
        cursor=(cursor+1)%317;
        pulse[i]=(clock++ % 8192)==0 ? .25f : 0.f;
    }
    return 0;
}

int main () {
    auto root=std::getenv ("XDG_RUNTIME_DIR");
    if (!root || std::strcmp (root,"/test/runtime") || !access ("/dev/snd",F_OK)) return 1;
    auto c=jack_client_open ("RoundTrip",JackNoStartServer,nullptr);
    if (!c) return 2;
    in=jack_port_register (c,"receive",JACK_DEFAULT_AUDIO_TYPE,JackPortIsInput,0);
    back=jack_port_register (c,"back",JACK_DEFAULT_AUDIO_TYPE,JackPortIsOutput,0);
    tick=jack_port_register (c,"tick",JACK_DEFAULT_AUDIO_TYPE,JackPortIsOutput,0);
    if (!in || !back || !tick || jack_set_process_callback (c,process,nullptr) || jack_activate (c)) return 3;
    std::printf ("ready %u\n",jack_get_buffer_size (c));
    std::fflush (stdout);
    for (;;) {
        auto cmd=std::getchar ();
        if (cmd=='q' || cmd==EOF) break;
        quiet.store (cmd=='m');
    }
    return jack_client_close (c);
}
