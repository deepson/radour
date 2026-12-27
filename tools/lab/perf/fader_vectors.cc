// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-AMP. Fixture generator for the Waf build of libardour, Linux only.
// The test executable uses -fno-access-control solely to seed/read the
// internal gain and to exercise offline automation on a stopped Dummy session.
// No DSP or gain interpolation is reimplemented here.
#include "ardour/amp.h"
#include "ardour/audio_buffer.h"
#include "ardour/audioengine.h"
#include "ardour/automation_list.h"
#include "ardour/buffer_set.h"
#include "ardour/gain_control.h"
#include "common.h"
#include <glibmm/miscutils.h>

#include <algorithm>
#include <cstdint>
#include <fstream>
#include <iostream>
#include <limits>
#include <memory>
#include <stdexcept>
#include <vector>
#include <xmmintrin.h>

using namespace ARDOUR;

namespace {

void require (bool condition, const char* message)
{
    if (!condition) {
        throw std::runtime_error (message);
    }
}

class Vectors {
public:
    Vectors (Session& session, std::ostream& out, bool trim)
        : out (out)
        , trim (trim)
        , gain (std::make_shared<GainControl> (session, trim ? TrimAutomation : GainAutomation))
        , amp (session, trim ? "Trim" : "Fader", gain, !trim)
    {
        amp.activate ();
        amp.set_gain_automation_buffer (envelope.data ());
        auto list = gain->alist ();
        list->set_interpolation (Evoral::ControlList::Linear);
        list->fast_simple_add (Temporal::timepos_t (0), 0.125);
        list->fast_simple_add (Temporal::timepos_t (127), 1.25);
        list->fast_simple_add (Temporal::timepos_t (244), 0.25);
        list->fast_simple_add (Temporal::timepos_t (2048), 0.9375);
        list->fast_simple_add (Temporal::timepos_t (8192), 0.0);
        list->fast_simple_add (Temporal::timepos_t (49152), 0.0);
        list->fast_simple_add (Temporal::timepos_t (49217), 1.5);
    }

    void reset (float initial)
    {
        amp._current_gain = initial;
        amp._current_automation_sample = INT64_MAX;
        restart = true;
    }

    void block (unsigned channels, unsigned frames, std::int64_t start,
                float target, bool automate = false, bool silent = false)
    {
        require (frames > 0 && frames <= envelope.size (), "invalid block");
        BufferSet buffers;
        const ChanCount count (DataType::AUDIO, channels);
        buffers.ensure_buffers (count, frames);
        buffers.set_count (count);
        for (unsigned c = 0; c < channels; ++c) {
            float* dst = buffers.get_audio (c).data ();
            for (unsigned i = 0; i < frames; ++i) {
                random = random * 1664525u + 1013904223u;
                auto const x = float (int (random >> 8) - (1 << 23)) / float (1 << 22);
                dst[i] = x;
            }
            dst[0] = c % 2 ? -1.f : 1.f;
            if (frames >= 4) {
                dst[1] = -0.f;
                dst[2] = std::numeric_limits<float>::min ();
                dst[3] = -std::numeric_limits<float>::denorm_min ();
            }
            if (frames >= 6) {
                dst[4] = 0x1.fffffcp-127f; // largest subnormal
                dst[5] = -0x1.fffffcp-127f;
            }
            if (silent) {
                std::fill_n (dst, frames, 0.f);
            }
        }
        auto const end = start + frames;
        float const initial = amp._current_gain;
        gain->alist ()->set_automation_state (automate ? Play : Off);
        if (!automate) {
            gain->set_value_unchecked (target);
            target = gain->get_value (); // respect GainControl's actual allowed range
        }
        amp.setup_gain_automation (start, end, frames);
        require (amp._apply_gain_automation == automate, "could not prepare automation");
        write (std::uint32_t (channels));
        write (std::uint32_t (frames));
        write (std::uint32_t (restart | (automate << 1) | (silent << 2) | (trim << 3)));
        write (start);
        write (initial);
        write (target);
        if (automate) {
            samples (envelope.data (), frames);
        }
        for (unsigned c = 0; c < channels; ++c) {
            samples (buffers.get_audio (c).data (), frames);
        }
        amp.run (buffers, start, end, 1., frames, true);
        require (!amp._apply_gain_automation, "automation was not consumed");
        write (amp._current_gain);
        for (unsigned c = 0; c < channels; ++c) {
            samples (buffers.get_audio (c).data (), frames);
        }
        restart = false;
    }

private:
    template<typename T>
    void write (T value)
    {
        out.write (reinterpret_cast<char const*> (&value), sizeof (T));
    }

    void samples (float const* data, unsigned frames)
    {
        out.write (reinterpret_cast<char const*> (data), frames * sizeof (float));
    }

    std::ostream& out;
    bool trim;
    std::shared_ptr<GainControl> gain;
    Amp amp;
    std::vector<float> envelope = std::vector<float> (8192);
    std::uint32_t random = 17;
    bool restart = true;
};

void generate (Session& session, std::ostream& out)
{
    for (bool trim : {false, true}) {
        Vectors amp (session, out, trim);
        for (auto target : {0.f, 1.e-8f, 1.e-7f, 0.1f, 0.25f, 0.717f, 1.f, 1.5f, 10.f}) {
            if ((trim && target < 0.1f) || (!trim && target > 1.5f)) {
                continue;
            }
            for (auto channels : {1u, 2u, 6u, 64u}) {
                amp.reset (target);
                amp.block (channels, 257, 0, target);
            }
        }
        for (auto initial : {0.f, 1.e-5f, 1.00001e-5f, 0.125f, 0.99999f, 1.f, 1.5f}) {
            amp.reset (initial);
            std::int64_t pos = 0;
            for (auto frames : {1, 2, 3, 5, 7, 31, 32, 63, 64, 127, 128, 255, 512, 1024, 4096, 8192}) {
                amp.block (2, frames, pos, 0.f, false, frames == 127);
                pos += frames;
            }
            amp.block (2, 63, pos, 1.f);
            amp.block (2, 64, pos + 63, 0.25f);
        }
        amp.reset (0.25f);
        std::int64_t pos = 0;
        for (auto frames : {1, 2, 3, 5, 7, 31, 32, 63, 64, 127, 128, 255, 512, 1024, 4096, 8192}) {
            amp.block (6, frames, pos, 0.f, true, frames == 64);
            pos += frames;
        }
        for (int i = 0; i < 6; ++i) {
            amp.block (2, 4096, pos, 0.f, true);
            pos += 4096;
        }
        for (auto offset : {49149, 49152, 124, 125, 0, 2048, 49152}) {
            amp.block (2, offset == 124 ? 1 : 3, offset, 0.f, true);
        }
        amp.block (2, 1, 49155, 1.f);
        amp.block (2, 1024, 49156, 0.f, true);

        // Stress the exact differences between continuing an envelope and
        // resuming at a new position, with manual overrides and quiet blocks.
        amp.reset (0.717f);
        pos = 0;
        for (unsigned i = 0; i < 4096; ++i) {
            if (i % 31 == 0) {
                pos = (i % 2 ? 49150 : 126) + (i % 7);
            } else if (i % 19 == 0) {
                ++pos;
            }
            unsigned const frames = (i % 4 == 0) ? 1 : 1 + i % 15;
            amp.block (i % 13 ? 2 : 1, frames, pos, i % 2 ? 1.5f : 0.f, i % 17 != 0, i % 11 == 0);
            pos += frames;
        }
    }
}

// Only this temporary x86-64 oracle's calling thread is affected.
// Ardour's RCConfiguration and the user's profile are never modified.
struct TestFloatMode {
    static constexpr unsigned mask = _MM_FLUSH_ZERO_ON | 0x40;
    unsigned const initial = _mm_getcsr ();

    ~TestFloatMode () { _mm_setcsr (initial); }

    void write (Session& session, bool flush)
    {
        require ((initial & mask) == mask, "expected default Waf FTZ and DAZ");
        _mm_setcsr (flush ? initial : initial & ~mask);
        std::ofstream out (flush ? "flush.bin" : "ieee.bin", std::ios::binary);
        out.exceptions (std::ios::failbit | std::ios::badbit);
        generate (session, out);
        out.close ();
    }
};

} // namespace

int main (int argc, char** argv)
{
    if (argc != 2 || !std::ifstream (".synthetic-fader")) {
        return 2;
    }
    const auto rate = std::stoul (argv[1]);
    SessionUtils::init (false);
    auto session = SessionUtils::create_session (
        Glib::build_filename (Glib::get_current_dir (), "Session"), "Session", rate);
    if (!session) {
        return 3;
    }
    int result = 0;
    try {
        require (AudioEngine::instance ()->stop () == 0, "could not stop Dummy");
        require (session->nominal_sample_rate () == static_cast<samplecnt_t> (rate), "wrong sample rate");
        session->_bounce_processing_active = true;
        TestFloatMode fp;
        fp.write (*session, true);
        fp.write (*session, false);
    } catch (std::exception const& error) {
        std::cerr << error.what () << std::endl;
        result = 1;
    }
    session->_bounce_processing_active = false;
    SessionUtils::unload_session (session);
    SessionUtils::cleanup ();
    return result;
}
