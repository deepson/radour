// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <thread>

// Only in the disposable failure fixture. The extra code in the synthetic
// DLL waits for our release file, then dies on the next explicit marker.
// No PID lookup, signals to other processes or arbitrary plug-in binaries.
namespace probe {
template<class Plugin>
int check_faults(Plugin& plugin, int frames, const std::string& kind,
                 unsigned (*failed)(), void (*counts)(uint64_t*,uint64_t*)) {
    std::array<std::array<float,1024>,2> input{}, output{};
    float* src[] = {input[0].data(),input[1].data()};
    float* dst[] = {output[0].data(),output[1].data()};
    int sequence = 0, bypasses = 0;
    auto dry = [&](float marker) {
        ++sequence;
        for (int c=0; c<2; ++c) {
            for (int i=0; i<frames; ++i)
                src[c][i] = (2*c-1)*(i+1+sequence)/2048.f;
            output[c].fill(-8.f);
        }
        src[0][0] = marker;
        plugin.process(src, dst, int64_t(sequence+10000)*frames);
        const bool bypass = dst[0][0] == marker;
        const float gain = bypass ? 1.f : .5f;
        for (int c=0; c<2; ++c)
            for (int i=0; i<frames; ++i)
                if (dst[c][i] != src[c][i]*gain)
                    throw std::runtime_error("stale, mixed or missing block");
        bypasses += bypass;
        uint64_t late = 0, skipped = 0;
        counts(&late,&skipped);
        if (skipped != uint64_t(bypasses))
            throw std::runtime_error("wrong skip count");
        return bypass;
    };
    if (!dry(1.25f) || !dry(.25f) || failed())
        throw std::runtime_error("missing transient bypass");
    std::ofstream gate("/profile/wine/drive_c/resume-"+kind);
    gate << "resume\n";
    gate.close();
    if (!gate) throw std::runtime_error("release worker");
    for (int i=0; ; ++i) {
        if (failed() || i==60) throw std::runtime_error("did not resume");
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
        if (!dry(.75f)) break;
    }
    const int transient = bypasses;
    if (dry(.5f) || failed()) throw std::runtime_error("unstable recovery");
    if (!dry(1.5f) || !failed() || !dry(.375f))
        throw std::runtime_error("lost worker not isolated");
    return transient;
}
}
