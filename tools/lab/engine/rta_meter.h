// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#ifdef RADOUR_RUST_ANALYSIS
#include <stddef.h>
#include <stdint.h>
#include <vector>

// The session owner alone drives this interface. The input planes and the
// output arrays belong to C++ and are only borrowed during process().
extern "C" {
    struct RadourRta;
    struct RadourRtaOutput {
        float hz[512];
        int16_t tenths[512];
    };
    RadourRta* radour_rta_begin (uint32_t rate, uint32_t channels, uint32_t speed, uint32_t warp);
    size_t radour_rta_process (RadourRta*, float const*, size_t samples, RadourRtaOutput*);
    void radour_rta_end (RadourRta*);
}

// Read one common step directly from Delivery's rings. A missing channel
// or rejected step invalidates this tap until it has another full frame.
class RtaMeter {
    std::vector<float> input;
    RadourRtaOutput output {};
    size_t grid = 0;
    bool measured = false;
    RadourRta* state;

public:
    static constexpr unsigned step = 2048;

    RtaMeter (uint32_t rate, uint32_t channels, uint32_t speed, uint32_t warp)
        : input (channels <= 16 ? channels * step : 0)
        , state (radour_rta_begin (rate, channels, speed, warp)) {}
    RtaMeter (RtaMeter const&) = delete;
    RtaMeter& operator= (RtaMeter const&) = delete;
    ~RtaMeter () { radour_rta_end (state); }

    bool valid () const { return state != nullptr; }
    float* channel (size_t c) { return input.data () + c * step; }
    // A transition from a measured row to missing data must also publish
    // a change. The frequency grid is fixed for this handle's lifetime.
    bool process (bool complete) {
        bool const previous = measured;
        auto const n = radour_rta_process (state, input.data (), complete ? input.size () : 0, &output);
        measured = n > 0;
        if (measured) grid = n;
        return measured || previous;
    }
    size_t frequencies () const { return grid; }
    size_t bins () const { return measured ? grid : 0; }
    float hz (size_t i) const { return output.hz[i]; }
    int16_t tenths (size_t i) const { return output.tenths[i]; }
};
#endif
