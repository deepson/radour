// SPDX-License-Identifier: GPL-3.0-or-later
// Native test only. The driver wraps all scheduler/resource calls at link
// time and provides a fake system bus. Never link to the real bus library.
#include <algorithm>
#include <cassert>
#include <cerrno>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <sched.h>
#include <string_view>
#include <sys/resource.h>
#include <systemd/sd-bus.h>
#include <unistd.h>

void dawlab_audio_thread() noexcept;
void dawlab_follow_priority(int) noexcept;

namespace {
std::string_view scenario;
int policy=SCHED_OTHER, priority=0;
int fifo=0, reset=0, bus=0, limits=0, calls=0, reads=0;
int fail(int error) { errno=error; return -1; }
}

extern "C" {
int __wrap_sched_getscheduler(pid_t id) {
    assert(!id);
    ++reads;
    if (scenario=="inspect" || (scenario=="query" && reads>1)) return fail(ESRCH);
    return policy|SCHED_RESET_ON_FORK;
}

int __wrap_sched_getparam(pid_t id, sched_param* p) {
    assert(!id);
    if (scenario=="param") return fail(ESRCH);
    p->sched_priority=priority;
    return 0;
}

int __wrap_sched_setscheduler(pid_t id, int value, const sched_param* p) {
    assert(!id && (value&SCHED_RESET_ON_FORK));
    if ((value&~SCHED_RESET_ON_FORK)==SCHED_FIFO) {
        ++fifo;
        assert(p->sched_priority==(fifo==1 ? 5 : fifo==2 ? 3 : 7));
        if (scenario=="deny" || scenario=="fallback" || (fifo==2 && scenario=="follow")) return fail(EPERM);
        policy=SCHED_FIFO;
    } else {
        assert(value==SCHED_RESET_ON_FORK && !p->sched_priority);
        ++reset;
        if (scenario=="reset") return fail(EACCES);
        policy=SCHED_OTHER;
    }
    priority=p->sched_priority;
    return 0;
}

int __wrap_getrlimit(int resource, rlimit* limit) {
    ++limits;
    if (resource==RLIMIT_RTPRIO) {
        if (scenario=="rtprio") return fail(EIO);
        const bool direct=scenario=="fifo" || scenario=="follow" || scenario=="deny" || scenario=="fallback";
        *limit={direct ? 7UL : 0UL, 9};
    } else {
        assert(resource==RLIMIT_RTTIME);
        if (scenario=="rttime") return fail(EINVAL);
        *limit={scenario=="zero_time" ? 0UL : 4000UL, 8000};
    }
    return 0;
}

int __wrap_setrlimit(int resource, const rlimit* limit) {
    assert(resource==RLIMIT_RTTIME && limit->rlim_cur==3000 && limit->rlim_max==3000);
    return scenario=="set_time" ? fail(EPERM) : 0;
}

int sd_bus_open_system(sd_bus** ptr) {
    ++bus;
    if (scenario=="no_bus") return -ENOENT;
    *ptr=reinterpret_cast<sd_bus*>(&bus);
    return 0;
}

sd_bus* sd_bus_unref(sd_bus*) { return nullptr; }
void sd_bus_error_free(sd_bus_error*) {}
int sd_bus_set_method_call_timeout(sd_bus*, uint64_t usec) {
    assert(usec==250000);
    return scenario=="timeout_setup" ? -EINVAL : 0;
}

int sd_bus_get_property_trivial(sd_bus*, const char*, const char*, const char*, const char* member,
                                sd_bus_error* error, char type, void* ret) {
    if (!std::strcmp(member,"MaxRealtimePriority")) {
        assert(type=='i');
        if (scenario=="service") {
            if (error) error->name=SD_BUS_ERROR_SERVICE_UNKNOWN;
            return -EIO;
        }
        *static_cast<int32_t*>(ret)=scenario=="zero_priority" ? 0 : scenario=="low" ? 2 : 20;
    } else {
        assert(!std::strcmp(member,"RTTimeUSecMax") && type=='x');
        if (scenario=="timeout") return -ETIMEDOUT;
        *static_cast<int64_t*>(ret)=3000;
    }
    return 0;
}

int sd_bus_call_method(sd_bus*, const char*, const char*, const char*, const char* member,
                       sd_bus_error* error, sd_bus_message**, const char* types, ...) {
    assert(!std::strcmp(member,"MakeThreadRealtime") && !std::strcmp(types,"tu") && reset==1);
    va_list args;
    va_start(args,types);
    assert(va_arg(args,uint64_t)==static_cast<uint64_t>(gettid()));
    auto requested=va_arg(args,uint32_t);
    assert(requested==(scenario=="low" ? 2u : 5u));
    va_end(args);
    ++calls;
    if (scenario=="deny") {
        if (error) {
            error->name=SD_BUS_ERROR_ACCESS_DENIED;
            error->message="must not enter diagnostics";
        }
        return -EIO;
    }
    if (scenario!="empty_grant") {
        policy=SCHED_RR;
        priority=static_cast<int>(requested);
    }
    return 1;
}
}

int main(int argc, char** argv) {
    assert(argc==2);
    scenario=argv[1];
    if (scenario=="inherited" || scenario=="off_inherited") {
        policy=SCHED_RR;
        priority=7;
    }
    dawlab_audio_thread();
    const int initial_reads=reads;
    const int initial_bus=bus;
    const int initial_limits=limits;
    // The existing follow path may adjust direct FIFO only and stops
    // trying on the first failure. No repeated observation or logging.
    for (int p : {0, 5, 3, 3, 99, 99}) dawlab_follow_priority(p);
    assert(reads==initial_reads && bus==initial_bus && limits==initial_limits);
    std::printf("%d %d %d %d %d %d %d\n",fifo,reset,bus,limits,calls,policy,priority);
}
