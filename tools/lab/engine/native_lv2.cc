// SPDX-License-Identifier: GPL-3.0-or-later
// HOST-04/14. A single child owns one instance. Never reuse the shared
// buffer before a matching reply. Controls stay in the engine after failure.
#include "native_ace.h"
#include "../winhost/src/common/communication/capture_budget.h"
#if __has_include(<lv2/core/lv2.h>)
#include <lv2/core/lv2.h>
#else
#include <lv2/lv2plug.in/ns/lv2core/lv2.h>
#endif
#include <algorithm>
#include <chrono>
#include <cstring>
#include <fcntl.h>
#include <filesystem>
#include <memory>
#include <poll.h>
#include <spawn.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

namespace {
using namespace NativeAce;
using namespace std::chrono;
using Clock = steady_clock;
Status* status=nullptr;

struct File {
    int fd=-1;
    ~File () { if (fd>=0) close (fd); }
};

class Proxy {
    File wire;
    pid_t pid=-1;
    Block* block=nullptr;
    float* port[7] {};
    double rate;
    bool reset=true, failed=false;
    uint64_t serial=0;
    enum class Reply { ready, missing, broken };
    bool pending=false;
    Clock::time_point expires;

    Reply receive () {
        uint64_t ack=0;
        auto n=recv (wire.fd,&ack,sizeof ack,MSG_TRUNC|MSG_DONTWAIT);
        if (n<0 && (errno==EAGAIN || errno==EWOULDBLOCK || errno==EINTR)) return Reply::missing;
        return n==sizeof ack && ack==serial ? Reply::ready : Reply::broken;
    }

    // One fixed-size response per request, including the initial handshake.
    Reply exchange (void const* msg, size_t size, Clock::time_point end) {
        if (send (wire.fd,msg,size,MSG_DONTWAIT|MSG_NOSIGNAL)!=ssize_t (size)) return Reply::broken;
        for (;;) {
            auto left=duration_cast<nanoseconds> (end-Clock::now ()).count ();
            if (left<=0) return receive ();
            timespec timeout {left/1000000000,left%1000000000};
            pollfd f {wire.fd,POLLIN,0};
            auto n=ppoll (&f,1,&timeout,nullptr);
            if (n<0 && errno==EINTR) continue;
            if (n<0 || (n && !(f.revents&POLLIN))) return Reply::broken;
            auto reply=receive ();
            if (!n || reply!=Reply::missing) return reply;
        }
    }

    bool reaped () {
        auto n=waitpid (pid,nullptr,WNOHANG);
        if (n==pid || (n==-1 && errno==ECHILD)) pid=-1;
        return pid<0;
    }

    bool start () {
        auto command=std::filesystem::canonical ("/proc/self/exe").parent_path ()/"dawlab-native-worker";
        std::string bin=command.string ();
        char* argv[]={bin.data (),nullptr};
        char* env[]={nullptr};
        int pair[2];
        if (socketpair (AF_UNIX,SOCK_SEQPACKET|SOCK_CLOEXEC,0,pair)) return false;
        wire.fd=pair[0];
        File peer {pair[1]}, data {memfd_create ("radour-ace",MFD_CLOEXEC|MFD_ALLOW_SEALING)};
        if (data.fd<0 || ftruncate (data.fd,sizeof (Block)) ||
            fcntl (data.fd,F_ADD_SEALS,F_SEAL_SEAL|F_SEAL_SHRINK|F_SEAL_GROW)) return false;
        auto map=mmap (nullptr,sizeof (Block),PROT_READ|PROT_WRITE,MAP_SHARED,data.fd,0);
        if (map==MAP_FAILED) return false;
        block=new (map) Block {};
        // Move sources above the destination slots first. A worker cannot
        // inherit JACK, a session lock, an editor socket or command stdout.
        File a {fcntl (peer.fd,F_DUPFD_CLOEXEC,5)}, b {fcntl (data.fd,F_DUPFD_CLOEXEC,5)};
        posix_spawn_file_actions_t actions;
        if (a.fd<0 || b.fd<0 || posix_spawn_file_actions_init (&actions)) return false;
        pid_t child=-1;
        bool ok=!posix_spawn_file_actions_addopen (&actions,0,"/dev/null",O_RDWR,0) &&
            !posix_spawn_file_actions_adddup2 (&actions,0,1) &&
            !posix_spawn_file_actions_adddup2 (&actions,0,2) &&
            !posix_spawn_file_actions_adddup2 (&actions,a.fd,socket_fd) &&
            !posix_spawn_file_actions_adddup2 (&actions,b.fd,memory_fd) &&
            !posix_spawn_file_actions_addclosefrom_np (&actions,5) &&
            !posix_spawn (&child,bin.c_str (),&actions,nullptr,argv,env);
        posix_spawn_file_actions_destroy (&actions);
        if (!ok) return false;
        pid=child;
        return true;
    }

    bool process (uint32_t frames) {
        if (frames>maximum) return false;
        auto now=Clock::now ();
        if (pending) {
            // Only one request may be outstanding. Check once per block with
            // no extra wait. Ignore its output and clear the discontinuous
            // reverb tail before processing the next block.
            auto reply=now<expires ? receive () : Reply::broken;
            if (reply==Reply::missing) return false;
            pending=false;
            if (reply!=Reply::ready) return false;
            reset=true;
        }
        auto budget=nanoseconds (int64_t (std::max (1u,frames)*900000000.0/rate));
        budget=std::min (budget,50000000ns);
        bool recording=status->recording.load (std::memory_order_relaxed);
        if (recording) budget=nanoseconds (dawlab::capture_ns (budget.count ()));
        auto limit=!status->live ? 2s : recording ? budget : std::max (budget,19200000ns);
        auto bytes=frames*sizeof (float);
        for (int i=0;i<2;++i) {
            if (port[i]) memcpy (block->audio[i],port[i],bytes);
            else memset (block->audio[i],0,bytes);
        }
        block->mix=port[4] ? *port[4] : 0;
        block->room=port[5] ? *port[5] : 0;
        block->enable=port[6] ? *port[6] : 0;
        Request msg {++serial,frames,reset};
        reset=false;
        auto reply=exchange (&msg,sizeof msg,now+limit);
        if (reply!=Reply::ready) {
            pending=status->live && reply==Reply::missing;
            expires=now+50ms;
            return false;
        }
        for (int i=2;i<4;++i) if (port[i]) memcpy (port[i],block->audio[i],bytes);
        if (status->live && Clock::now ()>now+budget) status->late.fetch_add (1,std::memory_order_relaxed);
        return true;
    }

public:
    explicit Proxy (double r) : rate (r) { ++status->instances; }
    ~Proxy () {
        if (pid>0) {
            shutdown (wire.fd,SHUT_RDWR);
            for (int i=0;i<10 && !reaped ();++i) usleep (1000);
            if (pid>0 && !reaped ()) {
                kill (pid,SIGKILL);
                for (int i=0;i<100 && !reaped ();++i) usleep (1000);
            }
        }
        if (block) munmap (block,sizeof (Block));
        if (failed) --status->failed;
        --status->instances;
    }
    bool open () {
        if (!start ()) return false;
        Start msg {version,sizeof (Block),rate};
        return exchange (&msg,sizeof msg,Clock::now ()+3s)==Reply::ready;
    }
    void run (uint32_t n) {
        if (!failed) {
            if (process (n)) return;
            if (!pending || n>maximum) {
                failed=true;
                ++status->failed;
                shutdown (wire.fd,SHUT_RDWR);
            }
        }
        ++status->skipped;
        for (int i=0;i<2;++i) {
            if (!port[i+2] || port[i+2]==port[i]) continue;
            if (port[i]) memmove (port[i+2],port[i],sizeof (float)*n);
            else memset (port[i+2],0,sizeof (float)*n);
        }
    }

    static LV2_Handle create (LV2_Descriptor const*, double rate, char const*, LV2_Feature const* const*) {
        if (!status || !(rate>=8000 && rate<=384000)) return nullptr;
        try {
            auto self=std::make_unique<Proxy> (rate);
            return self->open () ? self.release () : nullptr;
        } catch (...) { return nullptr; }
    }
    static void connect (LV2_Handle h, uint32_t i, void* p) {
        if (i<7) static_cast<Proxy*> (h)->port[i]=static_cast<float*> (p);
    }
    // ACE Reverb clears its delay lines on either lifecycle event.
    static void clear (LV2_Handle h) { static_cast<Proxy*> (h)->reset=true; }
};
} // namespace

extern "C" bool dawlab_configure_ace (uint32_t v, NativeAce::Status* s) {
    if (v!=NativeAce::version || !s || status) return false;
    status=s;
    return true;
}

LV2_SYMBOL_EXPORT const LV2_Descriptor* lv2_descriptor (uint32_t i) {
    static const LV2_Descriptor plugin {
        NativeAce::uri,Proxy::create,Proxy::connect,Proxy::clear,
        [] (LV2_Handle h,uint32_t n) { static_cast<Proxy*> (h)->run (n); },
        Proxy::clear,[] (LV2_Handle h) { delete static_cast<Proxy*> (h); },
        [] (char const*) -> void const* { return nullptr; }
    };
    return i ? nullptr : &plugin;
}
