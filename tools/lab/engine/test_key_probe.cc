// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK probe. No automatic connections. This client publishes
// a virtual device and a separate application output. Both carry the
// same test key. The only input measures a manually selected strip.
#include <jack/jack.h>
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <unistd.h>

static jack_port_t *meter, *device, *application;
static std::atomic<float> peak {0.f};
static_assert (std::atomic<float>::is_always_lock_free);

static int process (jack_nframes_t n, void*) {
    static uint32_t phase=0;
    auto input=static_cast<float const*> (jack_port_get_buffer (meter,n));
    auto a=static_cast<float*> (jack_port_get_buffer (device,n));
    auto b=static_cast<float*> (jack_port_get_buffer (application,n));
    float high=0.f;
    for (jack_nframes_t i=0;i<n;++i) {
        high=std::max (high,std::abs (input[i]));
        a[i]=b[i]=(phase++ & 32) ? .5f : -.5f;
    }
    if (high>peak.load ()) peak.store (high);
    return 0;
}

static jack_port_t *ports[2], *sources[2];
static std::atomic<float> peaks[2] {};
static int pair_process (jack_nframes_t n,void*) {
    for (size_t j=0;j<2;++j) {
        if (sources[j]) {
            auto out=static_cast<float*> (jack_port_get_buffer (sources[j],n));
            for (jack_nframes_t i=0;i<n;++i) out[i]=((i&32) ? 1.f : -1.f)*(j ? .0625f : .03125f);
        }
        auto data=static_cast<float const*> (jack_port_get_buffer (ports[j],n));
        float high=0.f;
        for (jack_nframes_t i=0;i<n;++i) high=std::max (high,std::abs (data[i]));
        if (high>peaks[j].load ()) peaks[j].store (high);
    }
    return 0;
}

int main (int argc,char** argv) {
    auto root=std::getenv ("XDG_RUNTIME_DIR");
    if (!root || std::strcmp (root,"/test/runtime") || !access ("/dev/snd",F_OK)) return 1;
    bool sum=argc==2 && !std::strcmp (argv[1],"--sum");
    if (sum || (argc==2 && !std::strcmp (argv[1],"--pair"))) {
        auto c=jack_client_open (sum ? "SumProbe" : "AuxMeter",JackNoStartServer,nullptr);
        if (!c) return 2;
        if (sum) {
            for (int j=0;j<2;++j) {
                sources[j]=jack_port_register (c,j ? "capture_R" : "capture_L",JACK_DEFAULT_AUDIO_TYPE,
                                                JackPortIsOutput|JackPortIsPhysical,0);
                if (!sources[j]) return 2;
            }
        }
        int flags=sum ? JackPortIsInput|JackPortIsPhysical : JackPortIsInput;
        ports[0]=jack_port_register (c,"left",JACK_DEFAULT_AUDIO_TYPE,flags,0);
        ports[1]=jack_port_register (c,"right",JACK_DEFAULT_AUDIO_TYPE,flags,0);
        if (!ports[0] || !ports[1] || jack_set_process_callback (c,pair_process,nullptr) ||
            jack_activate (c)) return 3;
        std::puts ("ready");
        std::fflush (stdout);
        while (std::getchar ()=='p') {
            std::printf ("%.9g %.9g\n",peaks[0].exchange(0.f),peaks[1].exchange(0.f));
            std::fflush (stdout);
        }
        return jack_client_close (c);
    }
    auto c=jack_client_open ("KeyProbe",JackNoStartServer,nullptr);
    if (!c) return 2;
    meter=jack_port_register (c,"measure",JACK_DEFAULT_AUDIO_TYPE,JackPortIsInput,0);
    device=jack_port_register (c,"capture_key",JACK_DEFAULT_AUDIO_TYPE,JackPortIsOutput,0);
    application=jack_port_register (c,"envelope",JACK_DEFAULT_AUDIO_TYPE,JackPortIsOutput,0);
    if (!meter || !device || !application || jack_set_process_callback (c,process,nullptr) ||
        jack_activate (c)) return 3;
    std::puts ("ready");
    std::fflush (stdout);
    while (std::getchar ()=='p') {
        std::printf ("%.9g\n",peak.exchange (0.f));
        std::fflush (stdout);
    }
    return jack_client_close (c);
}
