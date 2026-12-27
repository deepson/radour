// SPDX-License-Identifier: GPL-3.0-or-later
// Run next to a development or installed proxy and worker. Reference is
// the bundled Waf plug-in. Every comparison is bitwise, including tails.
#include "native_ace.h"
#if __has_include(<lv2/core/lv2.h>)
#include <lv2/core/lv2.h>
#else
#include <lv2/lv2plug.in/ns/lv2core/lv2.h>
#endif
#include <cassert>
#include <chrono>
#include <csignal>
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <set>
#include <sys/wait.h>
#include <unistd.h>

namespace fs = std::filesystem;
using namespace NativeAce;

static std::set<pid_t> children () {
    std::ifstream in ("/proc/thread-self/children");
    std::set<pid_t> ids;
    for (pid_t p; in>>p;) ids.insert (p);
    return ids;
}

static LV2_Descriptor const* descriptor (void* lib) {
    auto entry=reinterpret_cast<LV2_Descriptor_Function> (dlsym (lib,"lv2_descriptor"));
    assert (entry && entry (0) && !strcmp (entry (0)->URI,uri) && !entry (1));
    return entry (0);
}

struct Insert {
    LV2_Descriptor const* p;
    LV2_Handle h;
    Block block {};
    explicit Insert (LV2_Descriptor const* plug, double rate) : p (plug) {
        LV2_Feature const* features[]={nullptr};
        h=p->instantiate (p,rate,"",features);
        assert (h);
        for (int i=0;i<4;++i) p->connect_port (h,i,block.audio[i]);
        p->connect_port (h,4,&block.mix);
        p->connect_port (h,5,&block.room);
        p->connect_port (h,6,&block.enable);
        p->activate (h);
    }
    void run (unsigned n, unsigned seed) {
        block.mix=0.25f+(seed%7)/12.f;
        block.room=0.4f+(seed%5)/10.f;
        block.enable=(seed%43)!=0;
        for (unsigned i=0;i<n;++i) {
            block.audio[0][i]=float (int ((i*7+seed)%257)-128)/256;
            block.audio[1][i]=float (int ((i+seed*3)%127)-64)/128;
        }
        p->run (h,n);
    }
    ~Insert () {
        p->deactivate (h);
        p->cleanup (h);
    }
};

int main (int argc, char** argv) {
    assert (argc==2);
    auto host=fs::canonical ("/proc/self/exe").parent_path ();
    auto proxy=dlopen ((host/"dawlab-ace.so").c_str (),RTLD_NOW|RTLD_LOCAL);
    auto direct=dlopen (argv[1],RTLD_NOW|RTLD_LOCAL);
    assert (proxy && direct);
    auto setup=reinterpret_cast<Setup> (dlsym (proxy,"dawlab_configure_ace"));
    Status status;
    assert (setup && !setup (version+1,&status) && setup (version,&status));
    auto dsp=descriptor (direct), via=descriptor (proxy);
    auto baseline=children ();
    for (unsigned rate : {44100,48000,96000}) {
        Insert a (dsp,rate), b (via,rate);
        size_t samples=0;
        for (unsigned n : {0,1,7,64,128,256,512,1024,8192,65536}) {
            for (unsigned i=0;i<80;++i) {
                if (i==31) for (auto k : {&a,&b}) {
                    k->p->deactivate (k->h);
                    k->p->activate (k->h);
                }
                a.run (n,i);
                b.run (n,i);
                for (int c=2;c<4;++c)
                    assert (!memcmp (a.block.audio[c],b.block.audio[c],n*sizeof (float)));
                samples+=2*n;
            }
        }
        assert (!status.skipped && !status.failed && status.instances==1);
        std::cout << "PASS native PCM " << rate << " Hz, " << samples << " f32\n";
    }
    status.live=true;
    {
        Insert victim (via,48000), direct_reset (dsp,48000);
        auto ids=children ();
        for (auto pid : baseline) ids.erase (pid);
        assert (ids.size ()==1);
        pid_t pid=*ids.begin ();
        assert (pid>1 && fs::equivalent ("/proc/"+std::to_string (pid)+"/exe",host/"dawlab-native-worker"));
        // Fill the delay lines. A late reply and its tail must not be mixed
        // into a later block, even if the child has already sent the reply.
        for (int i=0;i<32;++i) {
            victim.run (512,i+1);
            direct_reset.run (512,i+1);
        }
        assert (!status.failed && !status.skipped);
        status.recording=true;
        assert (!kill (pid,SIGSTOP));
        int state=0;
        for (int i=0;i<100;++i) {
            if (waitpid (pid,&state,WUNTRACED|WNOHANG)==pid) break;
            usleep (1000);
        }
        bool stopped=WIFSTOPPED (state);
        for (int i=0;i<3;++i) {
            victim.run (128,i+1);
            for (int c=0;c<2;++c)
                assert (!memcmp (victim.block.audio[c],victim.block.audio[c+2],128*sizeof (float)));
        }
        bool pending=!status.failed && status.skipped==3;
        assert (!kill (pid,SIGCONT));
        usleep (10000);
        status.recording=false;
        // The worker completed only the first outstanding request. LV2
        // activate clears the delay lines but preserves the mix smoother.
        // Compare with the real lifecycle on that exact input history.
        direct_reset.run (128,1);
        dsp->deactivate (direct_reset.h);
        dsp->activate (direct_reset.h);
        for (int i=0;i<20;++i) {
            direct_reset.run (512,i+128);
            victim.run (512,i+128);
            for (int c=2;c<4;++c)
                assert (!memcmp (direct_reset.block.audio[c],victim.block.audio[c],512*sizeof (float)));
        }
        assert (stopped && pending && !status.failed && status.skipped==3);
    }
    assert (baseline==children () && !status.failed && !status.instances);
    std::cout << "PASS native short stall, discarded reply and fresh tail\n";
    for (auto sig : {SIGKILL,SIGSTOP}) {
        auto skipped=status.skipped.load ();
        {
            Insert neighbor (via,48000);
            auto before=children ();
            Insert victim (via,48000);
            auto after=children ();
            for (pid_t pid : before) after.erase (pid);
            assert (after.size ()==1);
            pid_t pid=*after.begin ();
            assert (pid>1 && fs::equivalent ("/proc/"+std::to_string (pid)+"/exe",host/"dawlab-native-worker"));
            victim.run (128,1);
            status.recording=true;
            assert (!kill (pid,sig));
            auto t=std::chrono::steady_clock::now ();
            for (int i=0;i<32;++i) {
                if (i==31 && sig==SIGSTOP) usleep (60000);
                victim.run (128,i+1);
                for (int c=0;c<2;++c)
                    assert (!memcmp (victim.block.audio[c],victim.block.audio[c+2],128*sizeof (float)));
            }
            auto elapsed=std::chrono::steady_clock::now ()-t;
            assert (elapsed<std::chrono::milliseconds (500));
            status.recording=false;
            neighbor.run (128,1);
            assert (memcmp (neighbor.block.audio[0],neighbor.block.audio[2],128*sizeof (float)));
            assert (status.failed==1 && status.skipped==skipped+32 && status.instances==2);
        }
        assert (baseline==children () && !status.failed && !status.instances);
        std::cout << "PASS native failure " << sig << ", dry output, neighbor, reaping\n";
    }
}
