// SPDX-License-Identifier: GPL-3.0-or-later
// Private comparator for the Rust region reader. The driver creates a fresh
// 48 kHz stereo session and a private profile. No user sessions are opened.
#include "ardour/audio_track.h"
#include "ardour/audiofilesource.h"
#include "ardour/audioplaylist.h"
#include "ardour/region_factory.h"
#include "ardour/rc_configuration.h"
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
    ofstream fades ("fades.txt");
    fades << setprecision (17) << ticks << '\n';
    for (int shape = 0; shape < 5; ++shape) {
        for (auto initial : {64, 319, 2159, 4607}) {
            r->set_fade_in (shapes[shape], initial);
            r->set_fade_out (shapes[shape], initial);
            bool resizing = false;
            for (auto len : {initial, 127, 4789, 319, 64}) {
                if (resizing) {
                    r->set_fade_in_length (len);
                    r->set_fade_out_length (len);
                }
                resizing = true;
                fades << shape << ' ' << initial << ' ' << len << '\n';
                curve (fades, r->fade_in ());
                curve (fades, r->inverse_fade_in ());
                curve (fades, r->fade_out ());
                curve (fades, r->inverse_fade_out ());
            }
        }
    }
    if (!fades.flush ())
        throw runtime_error ("fade reference");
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

void playlist_reads (Session& session, ostream& meta, ostream& pcm) {
    PBD::LocaleGuard guard;
    auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
    auto playlist = dynamic_pointer_cast<AudioPlaylist> (track->playlist ());
    auto seed = dynamic_pointer_cast<AudioRegion> (playlist->region_list ()->front ());
    if (!seed || seed->length_samples () != 4800 || seed->n_channels () != 2)
        throw runtime_error ("playlist seed");

    const FadeShape shapes[] = {FadeLinear, FadeFast, FadeSlow, FadeConstantPower, FadeSymmetric};
    const samplepos_t starts[] = {123, 2925, 1510, 400, 3050, 3050, 5100, 7999};
    seed->set_position (Temporal::timepos_t (starts[0]));
    // This catches the original double decrement independently of the
    // Rust reader. The last sample belongs to the clip even when a disk
    // refill starts exactly there. The next one must already be silent.
    seed->set_fade_out_active (false);
    seed->set_envelope_active (false);
    seed->set_scale_amplitude (1.f);
    seed->set_opaque (true);
    for (int ch = 0; ch < 2; ++ch) {
        float last = 0.f;
        float dst[2] = {23.f, 23.f}, mix[2], gain[2];
        if (seed->read (&last, seed->length_samples () - 1, 1, ch) != 1 || last == 0.f)
            throw runtime_error ("need a non-silent source endpoint");
        if (playlist->read (dst, mix, gain, Temporal::timepos_t (seed->last_sample ()),
                            Temporal::timecnt_t (samplecnt_t (2)), ch).samples () != 2 ||
            dst[0] != last || dst[1] != 0.f)
            throw runtime_error ("playlist boundary sample");
    }
    for (int i = 1; i < 8; ++i) {
        auto r = RegionFactory::create (seed, true);
        r->set_length (Temporal::timecnt_t (samplecnt_t (1200 + i * 480)));
        r->set_start (Temporal::timepos_t (samplepos_t (i * 29)));
        if (r->start_sample () != i * 29)
            throw runtime_error ("source offset");
        playlist->add_region (r, Temporal::timepos_t (starts[i]));
    }
    const auto ticks = Temporal::timepos_t (samplepos_t (1)).val ();
    meta << setprecision (17);
    for (int mode = 0; mode < 16; ++mode) {
        auto regions = playlist->region_list ();
        if (regions->size () != 8)
            throw runtime_error ("playlist changed");
        const float input[2] = {mode & 1 ? 0.673f : 1.f, mode & 2 ? 1.127f : 1.f};
        for (int ch = 0; ch < 2; ++ch) {
            auto source = dynamic_pointer_cast<AudioFileSource> (seed->audio_source (ch));
            if (!source)
                throw runtime_error ("expected PCM file");
            source->set_gain (input[ch], true);
        }
        meta << "plan " << mode << ' ' << regions->size () << ' ' << ticks << ' '
             << input[0] << ' ' << input[1] << '\n';
        int i = -1;
        for (auto& entry : *regions) {
            ++i;
            auto r = dynamic_pointer_cast<AudioRegion> (entry);
            auto length = r->length_samples ();
            r->set_muted (mode == 15 || (i + mode) % 7 == 6);
            r->set_opaque (mode == 0 || (mode != 1 && (i + mode) % 3 != 1));
            r->set_scale_amplitude (i == 4 ? 0.f : (i == 3 ? -0.75f : 0.27f + 0.055f * i));
            r->set_envelope_active ((mode + i) % 4 != 3);
            r->set_fade_in (shapes[(i + mode) % 5], 71 + 36 * i);
            r->set_fade_out (shapes[(i + mode * 3) % 5], 183 + 49 * i);
            r->set_fade_in_active ((i + mode) % 4 != 0);
            r->set_fade_out_active ((i + mode) % 5 != 0);
            meta << r->position_sample () << ' ' << length << ' ' << r->start_sample () << ' ' << r->layer () << ' '
                 << r->muted () << ' ' << r->opaque () << ' ' << r->scale_amplitude () << ' '
                 << r->fade_in ()->back ()->when.samples () << ' '
                 << r->fade_out ()->back ()->when.samples () << '\n';
            curve (meta, r->envelope_active () ? r->envelope () : nullptr);
            curve (meta, r->fade_in_active () ? r->fade_in () : nullptr);
            curve (meta, r->fade_in_active () ? r->inverse_fade_in () : nullptr);
            curve (meta, r->fade_out_active () ? r->fade_out () : nullptr);
            curve (meta, r->fade_out_active () ? r->inverse_fade_out () : nullptr);
            for (int ch = 0; ch < 2; ++ch) {
                vector<float> src (length);
                if (r->read (src.data (), 0, length, ch) != length)
                    throw runtime_error ("raw playlist source");
                pcm.write (reinterpret_cast<const char*> (src.data ()), length * sizeof (float));
            }
        }
        for (int start : {0, 122, 123, 124, 193, 194, 195, 399, 402, 1510, 2925, 3049, 3050,
                          3200, 3298, 4499, 4920, 5899, 7998, 8192, 12558, 12559, 13000}) {
            // Disk refill boundaries and callback periods are independent.
            // Compare a fixed-page native read against the Rust queue too.
            constexpr int page_size = 509;
            constexpr int pages = 27;
            meta << "pages " << start << ' ' << page_size << ' ' << pages << '\n';
            for (int ch = 0; ch < 2; ++ch) {
                for (int p = 0; p < pages; ++p) {
                    vector<float> mix (page_size), gain (page_size), out (page_size, 123.f);
                    const auto done = playlist->read (out.data (), mix.data (), gain.data (),
                        Temporal::timepos_t (samplepos_t (start + p * page_size)),
                        Temporal::timecnt_t (samplecnt_t (page_size)), ch);
                    if (done.samples () != page_size)
                        throw runtime_error ("short read-ahead page");
                    pcm.write (reinterpret_cast<const char*> (out.data ()), page_size * sizeof (float));
                }
            }
            for (int n : {1, 2, 7, 64, 128, 251, 512, 2048, 4096, 13312}) {
                for (int ch = 0; ch < 2; ++ch) {
                    vector<float> mix (n), gain (n), out (n, 123.f);
                    const auto done = playlist->read (out.data (), mix.data (), gain.data (),
                        Temporal::timepos_t (samplepos_t (start)),
                        Temporal::timecnt_t (samplecnt_t (n)), ch);
                    if (done.samples () != n)
                        throw runtime_error ("short playlist read");
                    meta << "read " << ch << ' ' << start << ' ' << n << '\n';
                    pcm.write (reinterpret_cast<const char*> (out.data ()), n * sizeof (float));
                }
            }
        }
    }
}
// Compare the native relayer after actual moves through the stack, including
// the hidden/muted takes. Layer numbers are output only, not inputs to Rust.
void layer_order (Session &session) {
    auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
    auto p = dynamic_pointer_cast<AudioPlaylist> (track->playlist ());
    ofstream output ("layers.txt");
    auto list = p->region_list ();
    vector<shared_ptr<Region>> rows (list->begin (), list->end ());
    auto old = Config->get_layer_model ();
    for (auto order : {Manual, LaterHigher}) {
        Config->set_layer_model (order);
        for (size_t step = 0; step < 32; ++step) {
            auto r = rows[(step * 5 + step / 8) % rows.size ()];
            switch (step % 4) {
                case 0: p->raise_region_to_top (r); break;
                case 1: p->lower_region (r); break;
                case 2: p->raise_region (r); break;
                case 3: p->lower_region_to_bottom (r); break;
            }
            output << int (order == Manual) << ' ' << rows.size () << '\n';
            for (auto const& item : rows) {
                output << item->position_sample () << ' ' << item->length_samples () << ' '
                       << item->layering_index () << ' ' << item->layer () << '\n';
            }
        }
    }
    Config->set_layer_model (old);
    if (!output.flush ()) throw runtime_error ("layer positions");
}
// Save the layered fixture once. A second process reopens the XML, so
// the reference covers the actual serialized control values and sources.
void save_layers (Session& session) {
    auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
    auto p = dynamic_pointer_cast<AudioPlaylist> (track->playlist ());
    auto list = p->region_list ();
    size_t i = 0;
    for (auto const& item : *list) {
        auto r = dynamic_pointer_cast<AudioRegion> (item);
        r->set_muted (i == 2);
        r->set_fade_in_length (107 + i * 19);
        r->set_fade_out_length (213 + i * 45);
        ++i;
    }
    p->raise_region_to_top (list->front ());
    if (session.save_state ("") != 0) throw runtime_error ("save");
}

void from_snapshot (Session &session, ostream &meta, ostream &audio) {
    auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
    auto p = dynamic_pointer_cast<AudioPlaylist> (track->playlist ());
    if (p->region_list ()->size () != 8) throw runtime_error ("snapshot count");
    meta << track->id ().to_s () << '\n';
    for (auto bounds : {make_pair (0, 13000), make_pair (3327, 11119), make_pair (4922, 4923)}) {
        meta << bounds.first << ' ' << bounds.second << '\n';
        for (auto at = bounds.first; at < bounds.second;) {
            const int n = min (4096, bounds.second - at);
            vector<float> mix (n), gain (n), interleaved (n * 2);
            for (int ch = 0; ch < 2; ++ch) {
                vector<float> out (n, 123.f);
                auto done = p->read (out.data (), mix.data (), gain.data (),
                    Temporal::timepos_t (samplepos_t (at)), Temporal::timecnt_t (samplecnt_t (n)), ch);
                if (done.samples () != n) throw runtime_error ("snapshot read");
                for (int j = 0; j < n; ++j) interleaved[j * 2 + ch] = out[j];
            }
            audio.write (reinterpret_cast<char const*> (interleaved.data ()), n * sizeof (float) * 2);
            at += n;
        }
    }
}
} // namespace

int main (int argc, char **argv) {
    if ((argc != 4 && argc != 5) || !ifstream (string (argv[1]) + "/.dawlab-stop-probe"))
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
        if (argc == 5 && string (argv[4]) == "read") {
            from_snapshot (*session, meta, pcm);
        } else {
            exercise (*session, meta, pcm);
            ofstream plans ("playlist.txt"), audio ("playlist.f32", ios::binary);
            playlist_reads (*session, plans, audio);
            layer_order (*session);
            if (argc == 5 && string (argv[4]) == "save") save_layers (*session);
            if (!plans.flush () || !audio.flush ()) throw runtime_error ("playlist write");
        }
        if (!meta.flush () || !pcm.flush ()) throw runtime_error ("write");
    } catch (const exception &e) {
        cerr << e.what () << endl;
        rc = 1;
    }
    SessionUtils::unload_session (session);
    SessionUtils::cleanup ();
    return rc;
}
