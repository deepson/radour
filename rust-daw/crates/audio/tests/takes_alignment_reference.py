# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a temporary C++ reference from this checkout, then read test vectors.

Only the steady, armed single-route case is modelled. No DAW binary, backend,
session, plug-in or hardware is started. See doc/lab/lanes/takes-03.md.
"""
from pathlib import Path
import subprocess
import tempfile


LIBS = Path(__file__).resolve().parents[4] / "libs"


def excerpt(text, first, last):
    if text.count(first) != 1:
        raise ValueError(f"review native capture fixture, ambiguous marker {first!r}")
    at = text.index(first)
    return text[at:text.index(last, at) + len(last)]


def compile_source():
    disk = (LIBS / "ardour/disk_writer.cc").read_text()
    header = (LIBS / "ardour/ardour/disk_writer.h").read_text()
    route = (LIBS / "ardour/route.cc").read_text()
    spans = (LIBS / "temporal/temporal/range.h").read_text()
    ranges = (LIBS / "temporal/range.cc").read_text()
    # Check the assumptions around the extracted code. Explicitly review
    # this test if Route changes the forward clock or Session the drain cap.
    for statement in (
        "const samplecnt_t latency_offset = speed * (_signal_latency + _output_latency);",
        "start_sample += latency_offset;",
        "end_sample += latency_offset;",
        "proc->run (bufs, start_sample - latency, end_sample - latency, pspeed, nframes,",
        "proc->set_playback_offset (_signal_latency + _output_latency);",
        "proc->set_capture_offset (in_latency);",
    ):
        if statement not in route:
            raise ValueError(f"review Route clock at {statement}")
    if "*left > nominal_sample_rate () / 10" not in (LIBS / "ardour/session_process.cc").read_text():
        raise ValueError("review Session tail bound")

    # Preserve the source notices in the ephemeral translation unit. The
    # selected methods and templates are compiled verbatim, not reimplemented.
    temporal_types = (LIBS / "temporal/temporal/types.h").read_text()
    ardour_types = (LIBS / "ardour/ardour/types.h").read_text()
    files = [disk, header, route, spans, ranges, temporal_types, ardour_types]
    notices = "\n".join(text[:text.index("*/") + 2] for text in files)
    return "\n".join([
        notices,
        """
#include <algorithm>
#include <cassert>
#include <cstdint>
#include <iostream>
#include <limits>
#include <optional>
#include <vector>
#define DEBUG_TRACE(...) ((void)0)
using samplepos_t = int64_t;
using samplecnt_t = int64_t;
constexpr auto max_samplepos = std::numeric_limits<int64_t>::max();
namespace Temporal {
""",
        excerpt(temporal_types, "enum OverlapType {", "\n};"),
        excerpt(spans, "template<typename T>\n/*LIBTEMPORAL_API*/ OverlapType coverage_inclusive_ends", "\n}"),
        "template<typename T> OverlapType coverage_exclusive_ends(T,T,T,T);\n}",
        "using Temporal::OverlapType;",
        excerpt(ranges, "template<> OverlapType Temporal::coverage_exclusive_ends<int64_t>", "\n}"),
        excerpt(ardour_types, "enum AlignStyle {", "\n};"),
        """
struct Location {
    int64_t first, last;
    int64_t start_sample() const { return first; }
    int64_t end_sample() const { return last; }
};
struct Fixture {
    struct {
        bool get_punch_in() const { return true; }
        bool get_punch_out() const { return true; }
    } config;
    Location punch;
    int64_t pos;
    Fixture* locations() { return this; }
    Location* auto_punch_location() { return &punch; }
    int64_t transport_sample() const { return pos; }
    bool get_record_enabled() const { return true; }
    bool actively_recording() const { return pos >= punch.first && pos < punch.last; }
};
struct DiskWriter {
    Fixture _session;
    AlignStyle _alignment_style;
    Location* _loop_location = nullptr;
    int _last_possibly_recording = 0;
    bool _was_recording = false;
    int64_t _capture_offset, _playback_offset;
    int64_t _first_recordable_sample = max_samplepos, _last_recordable_sample = max_samplepos;
    int64_t _capture_captured = 0, _accumulated_capture_offset = 0;
    std::vector<int64_t> _xruns;
    std::optional<int64_t> _capture_start_sample;
    bool record_enabled() const { return true; }
    void check_record_status(int64_t, double, bool);
    void calculate_record_range(Temporal::OverlapType, int64_t, int64_t, int64_t&, int64_t&);
""",
        excerpt(header, "std::optional<samplecnt_t> pending_punch_audio", "\n\t}"),
        """
    void cycle(int64_t raw, int64_t nframes, int64_t capture, int64_t rate) {
        _session.pos = raw;
        _capture_offset = capture;
        const double speed = 1.;
        const int64_t _signal_latency = 0, _output_latency = _playback_offset;
        int64_t start_sample = raw, end_sample = raw + nframes;
""",
        excerpt(route, "const samplecnt_t latency_offset = speed", ";"),
        excerpt(route, "start_sample += latency_offset;", "end_sample += latency_offset;"),
        excerpt(disk, "samplecnt_t rec_offset = 0;", "->start_sample ();"),
        "check_record_status (start_sample, speed, can_record);",
        excerpt(disk, "nominally_recording = (can_record && re);",
                "calculate_record_range (ot, start_sample, nframes, rec_nframes, rec_offset);"),
        """
        }
        if (rec_nframes) _was_recording = true;
        _capture_captured += rec_nframes;
        auto left = pending_punch_audio(raw + nframes).value_or(0);
        std::cout << _first_recordable_sample << ' ' << _last_recordable_sample << ' '
                  << rec_offset << ' ' << rec_nframes << ' '
                  << (left > 0 && left <= rate / 10 ? left : 0) << '\\n';
    }
};
""",
        excerpt(disk, "void\nDiskWriter::check_record_status", "\n}"),
        excerpt(disk, "void\nDiskWriter::calculate_record_range", "\n}"),
        """
int main() {
    int64_t rate, begin, end, existing, playback, blocks;
    while (std::cin >> rate >> begin >> end >> existing >> playback >> blocks) {
        DiskWriter w;
        w._session.punch = { begin, end };
        w._alignment_style = existing ? ExistingMaterial : CaptureTime;
        w._playback_offset = playback;
        for (int64_t b = 0; b < blocks; ++b) {
            int64_t pos, frames, capture;
            if (!(std::cin >> pos >> frames >> capture)) return 2;
            w.cycle(pos, frames, capture, rate);
        }
    }
    return std::cin.eof() ? 0 : 1;
}
""",
    ])


def main():
    with tempfile.TemporaryDirectory(prefix="radour-align-") as directory:
        root = Path(directory)
        src = root / "reference.cc"
        src.write_text(compile_source())
        exe = root / "reference"
        subprocess.run(["c++", "-std=c++17", str(src), "-o", str(exe)], check=True)
        subprocess.run([str(exe)], check=True)


if __name__ == "__main__":
    main()
