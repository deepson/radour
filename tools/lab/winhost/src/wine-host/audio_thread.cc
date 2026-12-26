// SPDX-License-Identifier: GPL-3.0-or-later
// Runs in the Winelib process, before a dedicated DSP worker accepts RPCs.
// Never lower RLIMIT_RTTIME in the DAW, scanner, installer or wineserver.
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <sched.h>
#include <sys/resource.h>
#include <systemd/sd-bus.h>
#include <unistd.h>

namespace {
constexpr char service[]="org.freedesktop.RealtimeKit1";
constexpr char path[]="/org/freedesktop/RealtimeKit1";
thread_local bool direct=false;
thread_local int last=0;
thread_local int ceiling=0;

bool request_kit(sd_bus* bus) {
    int32_t priority=0;
    int64_t limit=0;
    if (sd_bus_set_method_call_timeout(bus,250000)<0 ||
        sd_bus_get_property_trivial(bus,service,path,service,"MaxRealtimePriority",nullptr,'i',&priority)<0 ||
        sd_bus_get_property_trivial(bus,service,path,service,"RTTimeUSecMax",nullptr,'x',&limit)<0 ||
        priority<1 || limit<=0) return false;
    rlimit rt{};
    if (getrlimit(RLIMIT_RTTIME,&rt)) return false;
    rt.rlim_max=std::min(rt.rlim_max,static_cast<rlim_t>(limit));
    rt.rlim_cur=std::min(rt.rlim_max,rt.rlim_cur);
    sched_param other{};
    if (rt.rlim_cur==0 || setrlimit(RLIMIT_RTTIME,&rt) ||
        sched_setscheduler(0,SCHED_OTHER | SCHED_RESET_ON_FORK,&other)) return false;
    return sd_bus_call_method(bus,service,path,service,"MakeThreadRealtime",
                              nullptr,nullptr,"tu",static_cast<uint64_t>(gettid()),
                              static_cast<uint32_t>(std::min(priority,5)))>=0;
}
}

void dawlab_audio_thread() noexcept {
    const char* mode=std::getenv("DAWLAB_WINE_RT");
    if (!mode || std::strcmp(mode,"1")) return;
    rlimit rt{};
    if (!getrlimit(RLIMIT_RTPRIO,&rt))
        ceiling=static_cast<int>(std::min<rlim_t>(rt.rlim_cur,99));
    const char* source="inherited";
    if ((sched_getscheduler(0)&~SCHED_RESET_ON_FORK)==SCHED_OTHER) {
        sched_param p{std::min(5,ceiling)};
        if (p.sched_priority && !sched_setscheduler(0,SCHED_FIFO|SCHED_RESET_ON_FORK,&p)) {
            direct=true;
            source="fifo";
            last=p.sched_priority;
        } else {
            sd_bus* bus=nullptr;
            source=(sd_bus_open_system(&bus)>=0 && request_kit(bus)) ? "rtkit" : "normal";
            sd_bus_unref(bus);
        }
    }
    sched_param p{};
    sched_getparam(0,&p);
    std::fprintf(stderr,"DAW Lab DSP tid=%d source=%s policy=%d priority=%d\n",
                 gettid(),source,sched_getscheduler(0)&~SCHED_RESET_ON_FORK,p.sched_priority);
}

// RTKit manages its own priority. Avoid repeated unsuccessful syscalls in
// process(), and never exceed either the granted limit or the audio driver.
void dawlab_follow_priority(int requested) noexcept {
    if (!direct || requested<1) return;
    sched_param p{std::min(ceiling,requested)};
    if (last!=p.sched_priority) {
        if (sched_setscheduler(0,SCHED_FIFO|SCHED_RESET_ON_FORK,&p)) direct=false;
        else last=p.sched_priority;
    }
}
