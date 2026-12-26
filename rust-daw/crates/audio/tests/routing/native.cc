// SPDX-License-Identifier: GPL-3.0-or-later
// PCM oracle using the linked libardour, with no Session, engine or plugin scan.
#include <cstdio>
#include <cstdlib>

// The headless executable must supply these UI symbols for Linux VST builds.
int vstfx_init (void*) { std::abort (); }
void vstfx_exit () { std::abort (); }
void vstfx_destroy_editor (struct _VSTState*) { std::abort (); }

#include "ardour/audio_buffer.h"
#include "ardour/chan_mapping.h"
#include "ardour/fixed_delay.h"
#include "ardour/mix.h"

using namespace ARDOUR;

int main ()
{
    copy_vector = default_copy_vector;
    mix_buffers_with_gain = default_mix_buffers_with_gain;
    mix_buffers_no_gain = default_mix_buffers_no_gain;
    const auto audio = DataType::AUDIO;
    constexpr unsigned n = 127;
    ChanMapping inputs[2], outputs[2], thru;
    for (unsigned i = 0; i < 2; ++i) {
        inputs[i].set (audio, 0, 2 * i);
        inputs[i].set (audio, 1, 4);
        inputs[i].set (audio, 2, 2 * i + 1);
        outputs[i].set (audio, 0, 3 - 2 * i);
        outputs[i].set (audio, 1, 2 - 2 * i);
    }
    thru.set (audio, 4, 4); // output -> input
    FixedDelay delay;
    delay.set (ChanCount (audio, 5), 37);
    AudioBuffer in[] = {n, n, n, n, n};
    AudioBuffer out[] = {n, n, n, n, n, n};
    AudioBuffer wet (n), sum (n);
    Sample tmp[n];
    for (unsigned block = 0; block < 69; ++block) {
        for (unsigned c = 0; c < 5; ++c) {
            for (unsigned f = 0; f < n; ++f) {
                unsigned t = block * n + f;
                tmp[f] = c == 4 ? (t % 23 == 0 ? 0.5f : 0.f)
                                : (int ((t * (c + 1) + c) % 97) - 48) / 128.f;
            }
            in[c].read_from (tmp, n);
        }
        for (unsigned i = 0; i < 2; ++i) {
            auto key = in[inputs[i].get (audio, 1)].data ();
            for (unsigned p = 0; p < 2; ++p) {
                auto src = in[inputs[i].get (audio, 2 * p)].data ();
                // Identical synthetic detector in both implementations.
                for (unsigned f = 0; f < n; ++f) {
                    tmp[f] = src[f] * (key[f] > 0 ? 0.25f : 1.f);
                }
                wet.read_from (tmp, n);
                auto dst = outputs[i].get (audio, p);
                delay.delay (audio, dst, out[dst], wet, n);
            }
        }
        delay.delay (audio, 4, out[4], in[thru.get (audio, 4)], n);
        out[5].silence (n);
        sum.read_from (out[4], n);
        sum.accumulate_with_gain_from (out[0], n, 0.5f);
        sum.accumulate_from (out[3], n);
        for (auto& channel : out) {
            if (fwrite (channel.data (), sizeof (Sample), n, stdout) != n) return 1;
        }
        if (fwrite (sum.data (), sizeof (Sample), n, stdout) != n) return 1;
    }
    return fflush (stdout) != 0;
}
