// SPDX-License-Identifier: GPL-3.0-or-later
// Runs in the Winelib process, before a dedicated DSP worker accepts RPCs.
// Never lower RLIMIT_RTTIME in the DAW, scanner, installer or wineserver.
#include <algorithm>
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <sched.h>
#include <sys/resource.h>
#include <systemd/sd-bus.h>
#include <time.h>
#include <unistd.h>

namespace {
constexpr char service[]="org.freedesktop.RealtimeKit1";
constexpr char path[]="/org/freedesktop/RealtimeKit1";
thread_local bool direct=false;
thread_local int last=0;
thread_local int ceiling=0;

// Setup only. Preserve both the direct FIFO and RTKit outcomes: a denied
// direct request can be followed by a successful RTKit request.
struct Outcome {
    const char* stage="skipped";
    int error=0;
    bool accepted=false;
};

struct BusError {
    sd_bus_error value{};
    ~BusError() { sd_bus_error_free(&value); }

    // Never log arbitrary bus messages, which can include user data.
    const char* category() const noexcept {
        if (!value.name) return "none";
        if (!std::strcmp(value.name,SD_BUS_ERROR_ACCESS_DENIED) ||
            !std::strcmp(value.name,SD_BUS_ERROR_AUTH_FAILED)) return "denied";
        if (!std::strcmp(value.name,SD_BUS_ERROR_SERVICE_UNKNOWN) ||
            !std::strcmp(value.name,SD_BUS_ERROR_NAME_HAS_NO_OWNER)) return "unavailable";
        if (!std::strcmp(value.name,SD_BUS_ERROR_TIMEOUT)) return "timeout";
        return "other";
    }
};

Outcome request_kit(sd_bus* bus, BusError& error) noexcept {
    int32_t priority=0;
    int64_t limit=0;
    int rc=sd_bus_set_method_call_timeout(bus,250000);
    if (rc<0) return {"timeout_setup",-rc};
    rc=sd_bus_get_property_trivial(bus,service,path,service,"MaxRealtimePriority",&error.value,'i',&priority);
    if (rc<0) return {"max_priority",-rc};
    rc=sd_bus_get_property_trivial(bus,service,path,service,"RTTimeUSecMax",&error.value,'x',&limit);
    if (rc<0) return {"max_time",-rc};
    if (priority<1 || limit<=0) return {"invalid_limits"};
    rlimit rt{};
    if (getrlimit(RLIMIT_RTTIME,&rt)) return {"read_rttime",errno};
    rt.rlim_max=std::min(rt.rlim_max,static_cast<rlim_t>(limit));
    rt.rlim_cur=std::min(rt.rlim_max,rt.rlim_cur);
    sched_param other{};
    if (rt.rlim_cur==0) return {"zero_rttime"};
    if (setrlimit(RLIMIT_RTTIME,&rt)) return {"set_rttime",errno};
    if (sched_setscheduler(0,SCHED_OTHER | SCHED_RESET_ON_FORK,&other)) return {"reset",errno};
    rc=sd_bus_call_method(bus,service,path,service,"MakeThreadRealtime",
                          &error.value,nullptr,"tu",static_cast<uint64_t>(gettid()),
                          static_cast<uint32_t>(std::min(priority,5)));
    if (rc<0) return {"make_realtime",-rc};
    return {"accepted",0,true};
}

struct Startup {
    const char* source="normal";
    Outcome fifo, kit;
    const char* bus_error="none";
};

Startup configure() noexcept {
    Startup result;
    rlimit rt{};
    if (!getrlimit(RLIMIT_RTPRIO,&rt))
        ceiling=static_cast<int>(std::min<rlim_t>(rt.rlim_cur,99));
    else result.fifo={"read_rtprio",errno};

    const int initial=sched_getscheduler(0);
    if (initial<0) {
        result.fifo={"read_policy",errno};
        return result;
    }
    if ((initial&~SCHED_RESET_ON_FORK)!=SCHED_OTHER) {
        result.source="inherited";
        return result;
    }

    sched_param p{std::min(5,ceiling)};
    if (p.sched_priority && !sched_setscheduler(0,SCHED_FIFO|SCHED_RESET_ON_FORK,&p)) {
        direct=true;
        last=p.sched_priority;
        result.fifo={"accepted",0,true};
        result.source="fifo";
        return result;
    }
    if (p.sched_priority) result.fifo={"set_fifo",errno};
    else if (!result.fifo.error) result.fifo={"zero_rtprio"};

    sd_bus* bus=nullptr;
    BusError error;
    const int rc=sd_bus_open_system(&bus);
    result.kit=rc<0 ? Outcome{"open_bus",-rc} : request_kit(bus,error);
    if (result.kit.accepted) result.source="rtkit";
    result.bus_error=error.category();
    sd_bus_unref(bus);
    return result;
}

long long timestamp(clockid_t clock) noexcept {
    timespec stamp{};
    return clock_gettime(clock,&stamp) ? 0LL : stamp.tv_sec*1000000000LL+stamp.tv_nsec;
}
}

void dawlab_audio_thread() noexcept {
    const char* mode=std::getenv("DAWLAB_WINE_RT");
    const bool requested=mode && !std::strcmp(mode,"1");
    const Startup status=requested ? configure() : Startup{};

    // One startup record, before the VST2/VST3 RPC listener starts. Keep
    // the old prefix for benchmark.py. A successful request alone does
    // not prove that the scheduling policy was actually granted.
    sched_param p{};
    const int param_error=sched_getparam(0,&p) ? errno : 0;
    const int policy=sched_getscheduler(0);
    const int policy_error=policy<0 ? errno : 0;
    std::fprintf(stderr,
        "DAW Lab DSP tid=%d source=%s policy=%d priority=%d pid=%d request=%s "
        "fifo=%s fifo_errno=%d kit=%s kit_errno=%d bus_error=%s "
        "policy_errno=%d priority_errno=%d boot_ns=%lld unix_ns=%lld\n",
        gettid(),status.source,policy<0 ? -1 : policy&~SCHED_RESET_ON_FORK,
        param_error ? -1 : p.sched_priority,getpid(),requested ? "auto" : "normal",
        status.fifo.stage,status.fifo.error,status.kit.stage,status.kit.error,
        status.bus_error,policy_error,param_error,timestamp(CLOCK_BOOTTIME),timestamp(CLOCK_REALTIME));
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
