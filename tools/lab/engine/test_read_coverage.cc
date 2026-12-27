// SPDX-License-Identifier: GPL-3.0-or-later
// Compare the AudioPlaylist mask to the original Temporal::RangeList, not
// just the total coverage: order is significant for audio region FX.
#include "ardour/audio_read_coverage.h"
#include "ardour/rt_midibuffer.h"
#include "backends/dummy/dummy_mix_order.h"
#include <iostream>
#include <memory>
#include <random>
#include <cstdlib>

using namespace Temporal;
using ARDOUR::AudioReadCoverage;

// Both the disk reader and the trigger box consume this representation.
// Check the complete payload after subsequent writes, pool growth and reuse.
static void check_midi_messages ()
{
    ARDOUR::RTMidiBuffer buffer;
    constexpr unsigned sizes[] = {7, 47, 251, 3, 127, 130, 1024, 17, 5, 65, 256, 4};
    constexpr unsigned count = 2050;
    for (unsigned pass = 0; pass < 3; ++pass) {
        buffer.clear ();
        std::vector<std::vector<uint8_t>> messages;
        for (unsigned i = 0; i < count; ++i) {
            if (i % 7 == 6) {
                messages.push_back ({0xb1, 1, uint8_t (i & 127)});
            } else {
                const auto n = sizes[(i + pass) % (sizeof (sizes) / sizeof (sizes[0]))];
                std::vector<uint8_t> bytes (n);
                bytes[0] = 0xf0;
                bytes[1] = 0x7d;
                for (unsigned j = 2; j < n - 1; ++j) bytes[j] = (j * 17 + i + pass) & 127;
                bytes.back () = 0xf7;
                messages.emplace_back (std::move (bytes));
            }
            auto const& bytes = messages.back ();
            if (buffer.write (i * 43, Evoral::MIDI_EVENT, bytes.size (), bytes.data ()) != bytes.size ()) {
                std::cerr << "MIDI write failed at " << i << "\n";
                std::exit (1);
            }
        }
        if (buffer.size () != count) std::exit (1);
        for (unsigned i = 0; i < count; ++i) {
            uint32_t size;
            auto data = buffer.bytes (buffer[i], size);
            auto const& expected = messages[i];
            if (buffer[i].timestamp != i * 43 || size != expected.size () ||
                !std::equal (expected.begin (), expected.end (), data)) {
                std::cerr << "MIDI data changed at pass " << pass << " event " << i << "\n";
                std::exit (1);
            }
        }
    }
    std::cout << "PASS 6150 channel and SysEx messages across three MIDI playlist renders\n";
}

int main ()
{
    check_midi_messages ();
    std::mt19937 input_gen (4431);
    for (unsigned count : {0, 1, 2, 3, 5, 63, 64, 65, 127, 128, 129, 301, 2048}) {
        std::vector<std::unique_ptr<unsigned>> inputs;
        for (unsigned i = 0; i < count; ++i) inputs.emplace_back (new unsigned (i));
        for (unsigned j = 0; j < 20; ++j) {
            unsigned next = 0;
            ARDOUR::dummy_mix_order<unsigned> (inputs, [&] (unsigned* port) {
                if (*port != next++) std::abort ();
            }, [] (unsigned const* port) { return *port; });
            if (next != count) return 3;
            std::shuffle (inputs.begin (), inputs.end (), input_gen);
        }
    }
    std::cout << "PASS 260 deterministic mix orders, 0 to 2048 sources\n";
    Temporal::set_superclock_ticks_per_second (282240000);
    Temporal::set_sample_rate (48000);
    std::mt19937 gen (17642);
    std::vector<Range> result;
    size_t probes = 0;
    for (unsigned batch = 0; batch < 320; ++batch) {
        AudioReadCoverage mask;
        RangeList native;
        auto at = [&] (unsigned n) {
            timepos_t t (static_cast<samplepos_t> (2 * n + (batch % 2 ? 3000000000LL : 0)));
            return (gen () % 4) ? t : t.increment ();
        };
        auto compare = [&] (Range const& r) {
            mask.subtract (r, result);
            auto old = r.subtract (native).get ();
            // Subtracting a body covering a single last sample sometimes
            // leaves [end,end) behind. It contributes no PCM or read.
            old.remove_if ([] (Range const& r) { return r.empty (); });
            if (old.size () != result.size () || !std::equal (old.begin (), old.end (), result.begin ())) {
                std::cerr << "difference at batch " << batch << " probe " << probes << "\n";
                std::cerr << "source = " << r.start ().samples () << " " << r.end ().samples () << " size " << old.size () << " vs " << result.size () << "\n";
                for(auto const& x:old) std::cerr << "old "<< x.start().samples()<<".."<<x.end().samples()<<"\n";
                for(auto const& x:result) std::cerr << "new "<< x.start().samples()<<".."<<x.end().samples()<<"\n";
                std::exit (1);
            }
            ++probes;
        };
        for (unsigned n = 0; n < 36; ++n) {
            unsigned k = (batch % 3 == 0 ? 2 * n : gen () % 84);
            Range body (at (k), at (k + (batch % 3 == 0 ? 1 : 1 + gen () % 12)));
            compare (body);
            mask.add (body);
            native.add (body);
            compare (body);
            compare (Range (at (0), at (96)));
            unsigned q = gen () % 90;
            compare (Range (at (q), at (q + 1 + gen () % 8)));
        }
    }
    AudioReadCoverage mask;
    for (unsigned i = 0; i < 10000; ++i) {
        mask.add (Range (2 * i, 2 * i + 1));
    }
    mask.subtract (Range (0, 20000), result);
    if (result.size () != 10000) return 1;
    for (size_t i = 0; i < result.size (); ++i) {
        if (!(result[i] == Range (2 * i + 1, 2 * i + 2))) return 2;
    }
    std::cout << "PASS " << probes << " ordered RangeList comparisons and 10000 separated bodies\n";
}
