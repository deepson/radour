// SPDX-License-Identifier: GPL-3.0-or-later
// IO-02. Standalone JACK effect. The test connects every port manually.
#include <jack/jack.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <unistd.h>

static jack_port_t *in, *left, *right;
static int process (jack_nframes_t n,void*) {
    auto input=static_cast<float const*> (jack_port_get_buffer (in,n));
    auto l=static_cast<float*> (jack_port_get_buffer (left,n));
    auto r=static_cast<float*> (jack_port_get_buffer (right,n));
    for (jack_nframes_t i=0;i<n;++i) {
        l[i]=-.5f*input[i];
        r[i]= .25f*input[i];
    }
    return 0;
}

int main () {
    auto root=std::getenv ("XDG_RUNTIME_DIR");
    if (!root || std::strcmp (root,"/test/runtime") || !access ("/dev/snd",F_OK)) return 1;
    auto c=jack_client_open ("StereoFX",JackNoStartServer,nullptr);
    if (!c) return 2;
    in=jack_port_register (c,"dry",JACK_DEFAULT_AUDIO_TYPE,JackPortIsInput,0);
    left=jack_port_register (c,"left",JACK_DEFAULT_AUDIO_TYPE,JackPortIsOutput,0);
    right=jack_port_register (c,"right",JACK_DEFAULT_AUDIO_TYPE,JackPortIsOutput,0);
    if (!in || !left || !right || jack_set_process_callback (c,process,nullptr) ||
        jack_activate (c)) return 3;
    std::puts ("ready");
    std::fflush (stdout);
    std::getchar ();
    return jack_client_close (c);
}
