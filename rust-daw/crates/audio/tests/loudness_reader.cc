// SPDX-License-Identifier: GPL-3.0-or-later
// METER-02. A true peak is the maximum of separate, continuous channels.
#include <cstdio>
#include "loudness_limits/reader.h"

using PCM = std::vector<float>;

class Reader : public AudioGrapher::LoudnessReader {
public:
    Reader (unsigned rate, unsigned channels, size_t frames, bool ebu)
        : LoudnessReader (rate, channels, frames * channels) {
        assert (_dbtp_plugins.size () == channels && _ebur_plugin);
        if (!ebu) {
            delete _ebur_plugin;
            _ebur_plugin = nullptr;
        }
    }
};

static float reference (unsigned rate, size_t page, PCM const& pcm) {
    VampTruePeak meter (rate);
    bool ok = meter.initialise (1, page, page);
    assert (ok && pcm.size () % page == 0);
    for (size_t i = 0; i < pcm.size (); i += page) {
        auto samples = pcm.data () + i;
        meter.process (&samples, Vamp::RealTime::frame2RealTime (i, rate));
    }
    return meter.getRemainingFeatures ().at (0).at (0).values.at (0);
}

static float measured (Reader& meter, size_t page, bool ebu, PCM const& left, PCM const& right) {
    PCM block (page * 2);
    for (size_t i = 0; i < left.size (); i += page) {
        for (size_t j = 0; j < page; ++j) {
            block[2*j] = left[i+j];
            block[2*j+1] = right[i+j];
        }
        meter.process ({block.data (), int64_t (block.size ()), 2});
    }
    float i = -200.f, s = -200.f;
    assert (meter.get_loudness (&i, &s) == ebu);
    // Keep EBU processing on/off as specified. A positive target disables
    // loudness gain selection alone, leaving the true-peak branch at 0 dBTP.
    const float peak = meter.calc_peak (1.f, 0.f);
    assert (std::isfinite (peak) && peak == meter.calc_peak (1.f, 0.f));
    // Also cover a normal joint request after finalisation. The reader
    // returns the divisor required to meet both targets without a limiter.
    const float loudness = i > -180.f ? i : s;
    const float divisor = std::max (peak / std::pow (10.f, -.05f),
        loudness > -180.f ? std::pow (10.f, .05f * (loudness + 23.f)) : 0.f);
    assert (std::abs (meter.calc_peak (-23.f, -1.f) - divisor) < 1e-6f);
    return peak;
}

int main () {
    unsigned failures[2] = {}, cases = 0;
    for (unsigned rate : {44100, 48000, 96000}) {
        for (size_t page : {64, 257, 1024, 4096, 8192}) {
            const size_t n = page * 2;
            auto compare = [&] (char const* name, PCM const& left, PCM const& right) {
                const float expected = std::max (reference (rate, page, left), reference (rate, page, right));
                float actual[2];
                for (bool ebu : {false,true}) {
                    Reader reader (rate, 2, page, ebu);
                    actual[ebu] = measured (reader, page, ebu, left, right);
                    reader.reset ();
                    float swapped = measured (reader, page, ebu, right, left);
                    if (actual[ebu] != expected || swapped != expected) ++failures[ebu];
                }
                if (rate == 48000 && page == 4096) {
                    std::printf ("%s 48 kHz, page 4096, dBTP reference %.6f, off %.6f, on %.6f\n",
                                 name, 20.*std::log10 (expected), 20.*std::log10 (actual[0]), 20.*std::log10 (actual[1]));
                }
                ++cases;
            };
            compare ("opposite", PCM (n, .8f), PCM (n, -.8f));
            compare ("unequal", PCM (n, .25f), PCM (n, .8f));
            PCM split (n);
            split[page-1] = split[page] = -.8f;
            compare ("one channel across blocks", split, PCM (n));
            for (bool ebu : {false,true}) {
                Reader mono (rate, 1, page, ebu);
                mono.process ({split.data (), int64_t (page), 1});
                mono.process ({split.data () + page, int64_t (page), 1});
                assert (mono.calc_peak (1.f, 0.f) == reference (rate, page, split));
            }
            PCM left (n), right (n);
            left[page-1] = right[0] = -.8f;
            compare ("unrelated channels", left, right);
            for (size_t i = 0; i < n; ++i) {
                left[i] = float (.3 * std::sin (i * .17));
                right[i] = float (.4 * std::sin (i * .61));
            }
            compare ("two tones", left, right);
        }
    }
    std::printf ("%u stereo cases, including channel swaps after reset, failures EBU off %u, on %u\n",
                 cases, failures[0], failures[1]);
    return failures[0] || failures[1];
}
