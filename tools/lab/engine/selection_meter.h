// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

// Off the audio thread only. Do not retain native buffers in Rust. Both
// analysers see each region/playlist read once, before final block padding.
#ifdef RADOUR_RUST_ANALYSIS
extern "C" {
    struct RadourLufs;
    RadourLufs* radour_lufs_begin (uint32_t, uint16_t, uint64_t);
    bool radour_lufs_push (RadourLufs*, uint32_t, float const*, size_t);
    double radour_lufs_end (RadourLufs*);
    struct RadourLevels { double integrated; double true_peak; double range_lu; };
    RadourLevels radour_lufs_finish (RadourLufs*);
}

class SelectionMeter {
    RadourLufs* state;
public:
    SelectionMeter (uint32_t rate, uint16_t channels, uint64_t frames)
        : state (radour_lufs_begin (rate, channels, frames)) {}
    SelectionMeter (SelectionMeter const&) = delete;
    SelectionMeter& operator= (SelectionMeter const&) = delete;
    ~SelectionMeter () {
        if (state) radour_lufs_end (state);
    }

    bool valid () const { return state != nullptr; }
    bool push (float const* buffer, samplecnt_t count, uint32_t channel) {
        return count > 0 && count <= 8192 &&
               radour_lufs_push (state, channel, buffer, static_cast<size_t> (count));
    }
    RadourLevels finish () {
        auto* current = state;
        state = nullptr;
        return radour_lufs_finish (current);
    }
};
#endif
