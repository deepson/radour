// SPDX-License-Identifier: GPL-3.0-or-later
// Probe the same search used by RegionFxPlugin, while an editor owns the
// automation list. A contested read must leave another control's answer
// untouched, and must finish without waiting for the writer to go away.
#include "ardour/audio_track.h"
#include "ardour/automatable.h"
#include "ardour/automation_list.h"
#include "ardour/gain_control.h"
#include "ardour/session.h"
#include "common.h"
#include <atomic>
#include <chrono>
#include <fstream>
#include <iostream>
#include <memory>
#include <thread>

using namespace ARDOUR;
using namespace Temporal;
using namespace std;

static int probe (Session& session)
{
    auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
    if (!track || session.naudiotracks () != 1) return 4;
    auto c = track->gain_control ();
    auto list = c->alist ();
    list->clear ();
    for (samplepos_t t : {100, 110, 150, 200}) {
        list->add (timepos_t(t), t / 200., false, false);
    }
    const auto scan = [&] (int ahead, int back) {
        Evoral::ControlEvent next (timepos_t (171), 0.);
        Evoral::ControlEvent prev (timepos_t (107), 0.);
        Automatable::find_next_ac_event (c, timepos_t(100), timepos_t(200), next);
        Automatable::find_prev_ac_event (c, timepos_t(200), timepos_t(100), prev);
        if (next.when == timepos_t(ahead) && prev.when == timepos_t(back)) return true;
        cerr << "expected " << ahead << "/" << back << ", received " << next.when.samples() << "/" << prev.when.samples() << endl;
        return false;
    };
    if (!scan (110, 150)) return 5;
    atomic<bool> finished {false};
    bool skipped = false;
    bool late = false;
    thread reader;
    {
        PBD::RWLock::WriterLock editor (list->lock ());
        reader = thread ([&] {
            skipped = scan (171, 107);
            finished.store (true);
        });
        auto const deadline = chrono::steady_clock::now () + chrono::seconds (2);
        while (!finished.load () && chrono::steady_clock::now () < deadline) {
            this_thread::sleep_for (chrono::milliseconds (1));
        }
        late = !finished.load ();
    }
    reader.join ();
    if (late) { cerr << "blocked on edit\n"; return 6; }
    if (!skipped) { cerr << "traversed events during write\n"; return 7; }
    if (!scan (110, 150)) return 8;
    list->clear ();
    if (!scan (171, 107)) return 9;
    cout << "PASS forward, reverse, contested read, release, empty list\n";
    return 0;
}

int main (int argc, char **argv)
{
    if (argc != 2 || !ifstream (string (argv[1]) + "/.dawlab-stop-probe")) return 2;
    SessionUtils::init ();
    Session* session = SessionUtils::load_session (argv[1], "Base");
    if (!session) return 3;
    int rc = probe (*session);
    SessionUtils::unload_session (session);
    SessionUtils::cleanup ();
    return rc;
}
