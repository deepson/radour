// SPDX-License-Identifier: GPL-3.0-or-later
// METER-02. Only exercise valid dimensions and the corrected constructors.
#include <cassert>
#include <cstdio>
#include <new>
#include "ardour/export_analysis.h"

using namespace ARDOUR;

// Mirror the pre-existing public data members as an independent layout check.
struct Layout {
    size_t width;
    float peak, truepeak, range, integrated, max_s, max_m;
    int histogram[540], hist_max;
    bool loudness, graph, dbtp;
    float gain;
    bool normalized;
    uint32_t channels, samples, freq[6];
    std::vector<std::vector<PeakData>> peaks;
    std::vector<std::vector<float>> spectrum;
    float *i, *s, *m, *pk;
    std::set<samplecnt_t> positions[2];
};
static_assert (sizeof (Layout) == sizeof (ExportAnalysis), "analysis size");
static_assert (alignof (Layout) == alignof (ExportAnalysis), "analysis alignment");

// Fail each graph allocation in turn. Container storage uses scalar new.
static int remaining = -1;
void* operator new[] (std::size_t n) {
    if (remaining == 0) throw std::bad_alloc ();
    if (remaining > 0) --remaining;
    return ::operator new (n);
}
void operator delete[] (void* p) noexcept { ::operator delete (p); }
void operator delete[] (void* p, std::size_t) noexcept { ::operator delete (p); }

static void populate (ExportAnalysis& a) {
    assert (!a.have_loudness && !a.have_dbtp && !a.have_lufs_graph && !a.normalized);
    assert (a.n_channels == 1 && a.n_samples == 0 && a.norm_gain_factor == 1.f);
    a.peak = .8f;
    a.truepeak = 1.1f;
    a.loudness_range = 10.f;
    a.integrated_loudness = -20.f;
    a.max_loudness_short = -18.f;
    a.max_loudness_momentary = -16.f;
    a.loudness_hist_max = 540;
    a.have_loudness = a.have_dbtp = a.have_lufs_graph = a.normalized = true;
    a.norm_gain_factor = .5f;
    a.n_channels = 2;
    a.n_samples = 177600;
    int n = 0;
    for (auto& h : a.loudness_hist) { assert (h == 0); h = ++n; }
    for (auto& f : a.freq) { assert (f == 0); f = ++n; }
    for (size_t j = 0; j < a.width; ++j) {
        assert (a.lgraph_i[j] == -200 && a.lgraph_s[j] == -200 && a.lgraph_m[j] == -200);
        assert (a.limiter_pk[j] == 0.f);
        a.lgraph_i[j] = float (j);
        a.lgraph_s[j] = float (j + 1);
        a.lgraph_m[j] = float (j + 2);
        a.limiter_pk[j] = float (j + 3);
    }
    a.peaks[0].front ().min = -.5f;
    a.peaks[1].back ().max = .75f;
    a.spectrum.back ().back () = .25f;
    a.truepeakpos[0].insert (5);
    a.truepeakpos[1].insert (a.width - 1);
}

static void check (ExportAnalysis const& a, size_t width, size_t bins) {
    assert (a.width == width && a.spectrum.size () == width && a.spectrum.back ().size () == bins);
    assert (a.peak == .8f && a.truepeak == 1.1f && a.loudness_range == 10.f);
    assert (a.integrated_loudness == -20.f && a.max_loudness_short == -18.f && a.max_loudness_momentary == -16.f);
    assert (a.loudness_hist_max == 540 && a.have_loudness && a.have_dbtp && a.have_lufs_graph);
    assert (a.norm_gain_factor == .5f && a.normalized && a.n_channels == 2 && a.n_samples == 177600);
    int n = 0;
    for (auto h : a.loudness_hist) assert (h == ++n);
    for (auto f : a.freq) assert (f == unsigned (++n));
    for (size_t j = 0; j < width; ++j) {
        assert (a.lgraph_i[j] == j && a.lgraph_s[j] == j + 1 && a.lgraph_m[j] == j + 2 && a.limiter_pk[j] == j + 3);
    }
    assert (a.peaks[0].front ().min == -.5f && a.peaks[1].back ().max == .75f);
    assert (a.spectrum.back ().back () == .25f);
    assert (a.truepeakpos[0].count (5) && a.truepeakpos[1].count (width - 1));
}

int main () {
    ExportAnalysis target (0, 0);
    populate (target);
    check (target, 800, 100);
    {
        ExportAnalysis source (2049, 211);
        populate (source);
        ExportAnalysis copy (source);
        check (copy, 2049, 211);
        for (int k = 0; k < 4; ++k) {
            remaining = k;
            bool failed = false;
            try { target = source; } catch (std::bad_alloc const&) { failed = true; }
            remaining = -1;
            assert (failed);
            check (target, 800, 100);
        }
        target = source;
        target = target;
        assert (copy.lgraph_i != source.lgraph_i && target.lgraph_i != source.lgraph_i);
        source.lgraph_i[0] = source.lgraph_s[0] = source.lgraph_m[0] = source.limiter_pk[0] = -1.f;
        source.loudness_hist[539] = 0;
        source.freq[5] = 0;
        source.peaks[1].clear ();
        source.spectrum.clear ();
        source.truepeakpos[1].clear ();
        check (copy, 2049, 211);
        check (target, 2049, 211);
    }
    check (target, 2049, 211);
    ExportAnalysis smaller;
    populate (smaller);
    target = smaller;
    check (target, 800, 200);
    std::printf ("ExportAnalysis %zu bytes, alignment %zu, all copy and allocation checks passed\n",
                 sizeof (ExportAnalysis), alignof (ExportAnalysis));
}
