// SPDX-License-Identifier: GPL-3.0-or-later
// Private comparator for the Rust region reader. The driver creates a fresh
// 48 kHz stereo session and a private profile. No user sessions are opened.
#include "ardour/audio_track.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/playlist.h"
#include "ardour/session.h"
#include "common.h"
#include "pbd/locale_guard.h"
#include <algorithm>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <vector>

using namespace ARDOUR;
using namespace std;

namespace {
void curve (ostream &meta, shared_ptr<AutomationList> const &list) {
    if (!list) {
        meta << "-\n";
        return;
    }
    const char *mode;
    switch (list->interpolation ()) {
    case Evoral::ControlList::Discrete:
        mode = "step";
        break;
    case Evoral::ControlList::Linear:
        mode = "linear";
        break;
    case Evoral::ControlList::Curved:
        mode = "spline";
        break;
    case Evoral::ControlList::Exponential:
        mode = "gain";
        break;
    case Evoral::ControlList::Logarithmic:
        mode = "log";
        break;
    default:
        throw runtime_error ("unknown law");
    }
    meta << mode << ' ' << list->descriptor ().upper << ' ' << list->events ().size ();
    for (auto *e : list->events ()) {
        meta << ' ' << e->when.samples () << ' ' << e->when.val () << ' ' << e->value;
    }
    meta << '\n';
}

void exercise (Session &session, ostream &meta, ostream &pcm) {
    PBD::LocaleGuard guard;
    auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
    if (!track || session.naudiotracks () != 1 || session.sample_rate () != 48000)
        throw runtime_error ("unexpected session");
    auto regions = track->playlist ()->region_list ();
    if (regions->size () != 1)
        throw runtime_error ("unexpected region count");
    auto r = dynamic_pointer_cast<AudioRegion> (regions->front ());
    if (!r || r->n_channels () != 2 || r->length_samples () != 4800 || r->has_region_fx () ||
        !session.config.get_use_region_fades ())
        throw runtime_error ("unexpected region");
    auto length = r->length_samples ();
    auto ticks = Temporal::timepos_t (samplepos_t (1)).val ();
    meta << setprecision (17);
    r->envelope ()->add (Temporal::timepos_t (samplepos_t (159)), 0.713, false, false);
    r->envelope ()->add (Temporal::timepos_t (samplepos_t (3803)), 0.275, false, false);
    const FadeShape shapes[] = {FadeLinear, FadeFast, FadeSlow, FadeConstantPower, FadeSymmetric};
    for (int shape = 0; shape < 5; ++shape) {
        r->set_fade_in (shapes[shape], 319);
        r->set_fade_out (shapes[4 - shape], 551);
        for (int state = 0; state < 8; ++state) {
            r->set_fade_in_active (state & 1);
            r->set_fade_out_active (state & 2);
            r->set_opaque (!(state & 4));
            r->set_envelope_active (state % 3 != 0);
            r->set_scale_amplitude (state == 0   ? 1.f
                                    : state == 4 ? 0.f
                                    : state == 5 ? -0.5f
                                                 : 0.831f);
            meta << "region " << shape << ' ' << state << ' ' << length << ' ' << ticks << ' '
                 << r->scale_amplitude () << ' ' << r->opaque () << '\n';
            curve (meta, r->envelope_active () ? r->envelope () : nullptr);
            curve (meta, r->fade_in_active () ? r->fade_in () : nullptr);
            curve (meta, r->fade_in_active () ? r->inverse_fade_in () : nullptr);
            curve (meta, r->fade_out_active () ? r->fade_out () : nullptr);
            curve (meta, r->fade_out_active () ? r->inverse_fade_out () : nullptr);
            for (int size : {1, 2, 7, 64, 127, 256, 512, 1024, 4096, 4800}) {
                for (int start :
                     {0, 1, 125, 158, 159, 316, 318, 319, 320, 3790, 4248, 4249, 4250, 4799}) {
                    auto n = min<samplecnt_t> (size, length - start);
                    for (int ch = 0; ch < 2; ++ch) {
                        meta << "read " << ch << ' ' << start << ' ' << n << '\n';
                        vector<float> src (n), out (n), gain (n), mix (n);
                        if (r->read (src.data (), start, n, ch) != n)
                            throw runtime_error ("source");
                        for (int i = 0; i < n; ++i)
                            out[i] = ((i * 73 + start * 7 + ch * 11) % 101 - 50) / 128.f;
                        pcm.write (reinterpret_cast<const char *> (src.data ()),
                                   n * sizeof (float));
                        pcm.write (reinterpret_cast<const char *> (out.data ()),
                                   n * sizeof (float));
                        if (r->read_at (out.data (), mix.data (), gain.data (),
                                        r->position_sample () + start, n, ch) != n)
                            throw runtime_error ("region");
                        pcm.write (reinterpret_cast<const char *> (out.data ()),
                                   n * sizeof (float));
                    }
                }
            }
        }
    }
}
} // namespace

int main (int argc, char **argv) {
    if (argc != 4 || !ifstream (string (argv[1]) + "/.dawlab-stop-probe"))
        return 2;
    ofstream meta (argv[2]), pcm (argv[3], ios::binary);
    if (!meta || !pcm)
        return 3;
    SessionUtils::init ();
    Session *session = SessionUtils::load_session (argv[1], "Base");
    if (!session)
        return 4;
    int rc = 0;
    try {
        exercise (*session, meta, pcm);
        if (!meta.flush () || !pcm.flush ())
            throw runtime_error ("write");
    } catch (const exception &e) {
        cerr << e.what () << endl;
        rc = 1;
    }
    SessionUtils::unload_session (session);
    SessionUtils::cleanup ();
    return rc;
}
