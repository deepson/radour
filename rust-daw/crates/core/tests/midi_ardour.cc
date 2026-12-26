// Independent reader for the synthetic fixtures only. The test extracts
// swing_position verbatim from the local Ardour source at build time.
#include <glib.h>
#include "smf.h"
#include "temporal/beats.h"
#include "swing.inc"
#include <cstdio>
#include <cstdlib>

int main (int argc, char** argv)
{
    if (argc != 2 && argc != 4) return 2;
    FILE* f = fopen (argv[1], "rb");
    if (!f) return 1;
    smf_t* smf = smf_load (f);
    fclose (f);
    if (!smf) return 1;
    if (argc == 2) {
        printf ("smf %d %u %d\n", smf->format, smf->ppqn, smf->number_of_tracks);
        int last = -1;
        for (int i = 0; i < smf_get_tempo_count (smf); ++i) {
            auto t = smf_get_tempo_by_number (smf, i);
            if (t->microseconds_per_quarter_note != last) {
                last = t->microseconds_per_quarter_note;
                printf ("tempo %zu %d\n", t->time_pulses, last);
            }
        }
    }
    for (int i = 1; i <= smf->number_of_tracks; ++i) {
        auto track = smf_get_track_by_number (smf, i);
        for (size_t j = 1; j <= track->number_of_events; ++j) {
            auto e = smf_track_get_event_by_number (track, j);
            auto data = e->midi_buffer;
            if (argc == 4) {
                // Compare attacks on the keys track, model offset zero, PPQN 1920.
                if (i != 2 || (data[0] & 0xf0) != 0x90 || !data[2]) continue;
                using Temporal::Beats;
                const auto grid = Beats::ticks (480);
                const auto t = Beats::ticks (e->time_pulses);
                auto snap = (t / grid) * grid;
                const int swing = atoi (argv[2]);
                if (swing) snap = swing_position (snap, grid, swing, Beats ());
                auto delta = Beats::ticks (llrintf ((snap - t).to_ticks ()) * (atoi (argv[3]) / 100.0));
                std::cout << (t + delta).to_ticks () << '\n';
                continue;
            }
            printf ("%d %zu ", i - 1, e->time_pulses);
            for (size_t k = 0; k < e->midi_buffer_length; ++k) {
                printf ("%02x", data[k]);
                // libsmf drops the SMF length of this short SysEx.
                if (k == 0 && data[0] == 0xf0) printf ("%02zx", e->midi_buffer_length - 1);
            }
            printf ("\n");
        }
    }
    smf_delete (smf);
}
