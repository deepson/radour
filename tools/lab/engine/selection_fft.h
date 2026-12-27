// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#ifdef RADOUR_RUST_ANALYSIS
// The synchronous owner submits channel-major windows. Each row is
// borrowed until the handle is destroyed, after copying to JSON.
extern "C" {
    struct RadourFft;
    struct RadourFftRow {
        uint64_t windows;
        size_t bins;
        int16_t const* low;
        int16_t const* mean;
        int16_t const* high;
    };
    RadourFft* radour_fft_begin (uint32_t, uint16_t);
    bool radour_fft_push (RadourFft*, uint16_t, float const*, size_t);
    bool radour_fft_end_range (RadourFft*);
    RadourFftRow radour_fft_row (RadourFft*);
    void radour_fft_drop (RadourFft*);
}
#endif
