// SPDX-License-Identifier: GPL-3.0-or-later
// Link the tree's two real Vamp plug-ins directly, instead of searching
// installed plug-ins or starting a session. The audio path from
// LoudnessReader::process through calc_peak is compiled unmodified.
#pragma once
#include <algorithm>
#include <cassert>
#include <cmath>
#include <cstdint>
#include <vector>
#include "vamp-plugins/EBUr128.h"
#include "vamp-plugins/TruePeak.h"

#define _VAMP_PLUGIN_LOADER_H_
_VAMP_SDK_PLUGSPACE_BEGIN(PluginLoader.h)
namespace Vamp { namespace HostExt {
struct PluginLoader {
    enum { ADAPT_ALL_SAFE };
    static PluginLoader* getInstance () {
        static PluginLoader loader;
        return &loader;
    }
    Plugin* loadPlugin (std::string const& id, float rate, int) {
        if (id == "libardourvampplugins:ebur128") return new VampEBUr128 (rate);
        if (id == "libardourvampplugins:dBTP") return new VampTruePeak (rate);
        return nullptr;
    }
};
}}
_VAMP_SDK_PLUGSPACE_END(PluginLoader.h)

#define AUDIOGRAPHER_SINK_H
#define AUDIOGRAPHER_ROUTINES_H
#define AUDIOGRAPHER_LISTED_SOURCE_H
namespace AudioGrapher {
using samplecnt_t = int64_t;
template<typename T> struct ProcessContext {
    const T* ptr;
    samplecnt_t count;
    unsigned n;
    const T* data () const { return ptr; }
    samplecnt_t samples () const { return count; }
    unsigned channels () const { return n; }
};
template<typename T> struct Sink { void process (ProcessContext<T> const&) = delete; };
template<typename T> struct ListedSource { void output (ProcessContext<T> const&) {} };
}
#include "audiographer/src/general/loudness_reader.cc"
