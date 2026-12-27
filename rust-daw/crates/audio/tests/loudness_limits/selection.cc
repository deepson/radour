// SPDX-License-Identifier: GPL-3.0-or-later
// METER-02. Test-only in-process Vamp loader and PCM source. Compile with
// host.rs. No session, plug-in search path, file or audio device is opened.
#include <algorithm>
#include <cassert>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <functional>
#include <iostream>
#include <memory>
#include <numeric>
#include <vector>
#include <nlohmann/json.hpp>
#include "ardour/export_analysis.h"

using Json = nlohmann::json;
using Sample = float;
using samplepos_t = int64_t;
using namespace std::chrono_literals;
using namespace ARDOUR;

static void require (bool ok, const char* message) {
    if (!ok) throw std::runtime_error (message);
}

#include "reader.h"
#include "audiographer/src/general/analyser.cc"

namespace PBD { struct ScopedConnection {}; }
struct Session {
    uint32_t rate;
    uint32_t sample_rate () const { return rate; }
};
struct AnalysisGraph {
    using SampleObserver = std::function<void (float const*, samplecnt_t, uint32_t)>;
    struct Signal {
        std::function<void (samplecnt_t, samplecnt_t)> emit;
        void connect_same_thread (PBD::ScopedConnection&, decltype (emit) callback) {
            emit = callback;
        }
    } Progress;
    bool stopped = false;
    AnalysisResults rows;
    explicit AnalysisGraph (Session*) {}
    void set_total_samples (samplecnt_t) {}
    void cancel () { stopped = true; }
    bool canceled () const { return stopped; }
    const AnalysisResults& results () const { return rows; }
};

static float accurate_coefficient_to_dB (float value) { return 20.f * log10f (value); }
#define RADOUR_RUST_ANALYSIS
#include "selection_meter.h"
#include "selection_loudness.inc.h"

static Json measure (uint32_t rate, uint32_t channels, samplecnt_t frames) {
    Session session {rate};
    SelectionLoudness meter (rate, false);
    Json native;
    auto read = [&] (AnalysisGraph& graph, const AnalysisGraph::SampleObserver& observe) {
        Analyser analyser (rate, channels, 8192, frames);
        // AnalysisGraph reads 8192 frames/channel. Chunker regroups the
        // interleaved data into 8192 *samples*, plus a possible partial block.
        float pcm[2 * 8192], channel[8192];
        samplecnt_t pos = 0;
        while (pos < frames && !graph.canceled ()) {
            const auto count = std::min<samplecnt_t> (8192, frames - pos);
            require (bool (std::cin.read (reinterpret_cast<char*> (pcm),
                                          count * channels * sizeof (float))), "short input");
            for (unsigned c = 0; c < channels; ++c) {
                for (int i = 0; i < count; ++i) channel[i] = pcm[i * channels + c];
                observe (channel, count, c);
            }
            for (samplecnt_t i = 0; i < count * channels; i += 8192) {
                const auto n = std::min<samplecnt_t> (8192, count * channels - i);
                analyser.process ({pcm + i, n, channels});
            }
            pos += count;
            graph.Progress.emit (pos, frames);
        }
        graph.rows["synthetic"] = analyser.result ();
        auto const& p = *graph.rows.at ("synthetic");
        native["true_dbtp"] = p.truepeak > 0 ? Json (accurate_coefficient_to_dB (p.truepeak)) : Json (nullptr);
        native["range_lu"] = p.loudness_range;
        native["first_channel_overs"] = p.truepeakpos[0];
        native["visible_s"] = p.have_loudness
            ? std::accumulate (std::begin (p.loudness_hist), std::end (p.loudness_hist), 0) : 0;
    };
    auto row = meter.read (session, "track", "region", 0, frames, channels, read);
    row["native"] = std::move (native);
    return row;
}

static size_t eight_graphs () {
    // Stress all graph fields with dense, long decimal values, both signs,
    // a full histogram and an overload marker in every column.
    SelectionLoudness meter (48000, true);
    ExportAnalysis data;
    data.n_channels = 2;
    data.n_samples = 900000;
    data.have_loudness = data.have_dbtp = true;
    data.peak = data.truepeak = 1.01f;
    std::fill_n (data.freq, 6, 199);
    std::fill_n (data.loudness_hist, 540, 10000000);
    Json report = {{"rate",48000}, {"revision",UINT64_MAX}, {"rows",Json::array ()}};
    for (unsigned c = 0; c < 2; ++c) {
        for (unsigned x = 0; x < data.width; ++x) {
            data.truepeakpos[c].insert (x);
            data.peaks[c][x] = {-1.234567e-12f, 9.876543e-12f};
        }
    }
    for (unsigned i = 0; i < 8; ++i) {
        auto row = meter.encode (data);
        row["name"] = std::string (512, '"');
        row["track"] = row["region"] = "18446744073709551615";
        row["integrated_source"] = "ardour";
        row["start"] = row["end"] = INT64_MAX;
        report["rows"].push_back (std::move (row));
    }
    return Json ({{"ok",true},{"result",report}}).dump ().size () + 1;
}

// Local test protocol. Three native-endian u32 values, then interleaved
// f32 samples. One line of JSON per measurement.
int main () {
    std::ios::sync_with_stdio (false);
    std::cout << eight_graphs () << std::endl;
    uint32_t header[3];
    while (std::cin.read (reinterpret_cast<char*> (header), sizeof (header))) {
        try {
            std::cout << measure (header[0], header[1], header[2]).dump () << std::endl;
        } catch (std::runtime_error const& error) {
            std::cout << Json ({{"error",error.what ()}}).dump () << std::endl;
        }
    }
}
