// SPDX-License-Identifier: GPL-3.0-or-later
// METER-02. A second run with explicit zero samples supplies the independent
// reference for the convolution at EOF, including the masked-overload case.
#include <algorithm>
#include <cassert>
#include <cmath>
#include <cstdio>
#include <vector>
#include "TruePeak.h"

using PCM = std::vector<float>;
struct Result {
    float level;
    PCM marks;
};

static Result finish (VampTruePeak& plugin) {
    auto output = plugin.getRemainingFeatures ();
    assert (output.size () == 2 && output.at (0).size () == 1 && output.at (1).size () == 1);
    auto const& level = output.at (0)[0].values;
    auto const& marks = output.at (1)[0].values;
    assert (level.size () == 1 && std::isfinite (level[0]));
    auto repeated = plugin.getRemainingFeatures ();
    assert (repeated.at (0)[0].values == level);
    assert (repeated.at (1)[0].values == marks);
    return {level[0], marks};
}

static void feed (VampTruePeak& plugin, PCM const& pcm, unsigned rate, size_t block, long first) {
    assert (pcm.size () % block == 0);
    for (size_t i = 0; i < pcm.size (); i += block) {
        const float* p = pcm.data () + i;
        auto stamp = Vamp::RealTime::frame2RealTime (first + long (i), rate);
        auto output = plugin.process (&p, stamp);
        assert (output.empty ());
    }
}

static Result analyse (unsigned rate, size_t block, PCM const& pcm, long first = 0) {
    VampTruePeak plugin (rate);
    plugin.reset (); // LoudnessReader also calls this before initialise.
    bool ready = plugin.initialise (1, block, block);
    assert (ready);
    feed (plugin, pcm, rate, block, first);
    return finish (plugin);
}

int main () {
    // At the midpoint both taps have sinc(1/2) = 2/pi. Apply the
    // 24-frame window independently of the plug-in's coefficient table.
    const double pi = std::acos (-1.);
    const double expected_pair = (4. / pi) * (.384 + .5 * std::cos (pi / 48.) + .116 * std::cos (pi / 24.));
    unsigned cases = 0, missed = 0, positions = 0, reset_errors = 0;
    for (unsigned rate : {44100, 48000, 96000}) {
        for (size_t block : {1, 2, 47, 48, 49, 64, 256, 1024, 4096, 8192}) {
            const size_t n = ((128 + block - 1) / block) * block;
            const size_t padding = ((48 + block - 1) / block) * block;
            const long first = 1234;
            for (size_t trailing = 0; trailing <= 48; ++trailing) {
                PCM pcm (n, 0.f);
                pcm[n - trailing - 2] = pcm[n - trailing - 1] = -1.f;
                const auto actual = analyse (rate, block, pcm, first);
                pcm.resize (n + padding, 0.f);
                const auto reference = analyse (rate, block, pcm, first);
                assert (std::abs (reference.level - expected_pair) < 1e-6);
                ++cases;
                if (actual.level != reference.level) ++missed;
                const float expected = float (first + long (n - trailing) - 2);
                const auto& marks = actual.marks;
                if (marks.empty () || marks.front () < first || marks.back () >= first + n ||
                    std::find (marks.begin (), marks.end (), expected) == marks.end () ||
                    !std::is_sorted (marks.begin (), marks.end ()) ||
                    std::adjacent_find (marks.begin (), marks.end ()) != marks.end ()) ++positions;
            }
            // An ordinary band-limited signal, then a long quiet tail. The
            // peak must be independent of block length and final extension.
            PCM ordinary (n, 0.f);
            for (size_t i = 0; i < 64; ++i) {
                ordinary[i] = float (0.25 * std::sin (i * 0.13) + 0.1 * std::sin (i * 0.4));
            }
            auto interior = analyse (rate, block, ordinary);
            assert (interior.marks.empty ());
            assert (interior.level == analyse (rate, 1, PCM (ordinary.begin (), ordinary.begin () + 128)).level);
            // Reset during the filter delay and after finalisation. Neither
            // history nor markers may reappear in the subsequent silent pass.
            VampTruePeak plugin (rate);
            bool ready = plugin.initialise (1, block, block);
            assert (ready);
            auto empty = finish (plugin);
            assert (empty.level == 0.f && empty.marks.empty ());
            plugin.reset ();
            PCM loud (n, 1.f);
            for (bool finalise : {false, true}) {
                feed (plugin, loud, rate, block, 0);
                if (finalise) finish (plugin);
                plugin.reset ();
                feed (plugin, PCM (n, 0.f), rate, block, 0);
                auto quiet = finish (plugin);
                if (quiet.level != 0.f || !quiet.marks.empty ()) ++reset_errors;
                plugin.reset ();
            }
        }
    }
    for (size_t n : {4096, 8192}) {
        PCM pcm (n, 0.f);
        pcm[1024] = pcm[1025] = .65f;
        pcm[n - 2] = pcm[n - 1] = -.8f;
        auto actual = analyse (48000, n, pcm);
        pcm.resize (2 * n, 0.f);
        auto reference = analyse (48000, n, pcm);
        std::printf ("masked %zu frames: actual %.6f dBTP, extended %.6f dBTP, marks %zu\n",
                     n, 20. * std::log10 (actual.level), 20. * std::log10 (reference.level), actual.marks.size ());
        assert (std::abs (reference.level - .8 * expected_pair) < 1e-6);
        if (actual.level != reference.level || actual.marks != PCM {float (n - 2)}) ++missed;
    }
    std::printf ("%u boundary cases + 2 masked, %u peak mismatches, %u marker errors, %u reset errors\n",
                 cases, missed, positions, reset_errors);
    return missed || positions || reset_errors;
}
