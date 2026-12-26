// SPDX-License-Identifier: GPL-3.0-or-later
// Private timing harness for copies of the actual Ardour state methods.
// The Python driver inserts the methods below. Nothing is loaded into the GUI.
#include <chrono>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <vector>
#include "pbd/locale_guard.h"
#include "pbd/enumwriter.h"
#include "pbd/types_convert.h"
#include "temporal/types_convert.h"
#include "ardour/audio_track.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/dB.h"
#include "ardour/event_type_map.h"
#include "ardour/evoral_types_convert.h"
#include "ardour/playlist.h"
#include "ardour/region_fx_plugin.h"
#include "ardour/session.h"
#include "ardour/source.h"
#include "ardour/types_convert.h"
#include "fade_event_cache.h"
#include "common.h"
#include "pbd/i18n.h"

using namespace std;
using namespace ARDOUR;
using namespace PBD;

namespace {
using Tick = chrono::steady_clock;
using ns = chrono::nanoseconds;

struct Times {
	int64_t properties, basic, envelope, forward, inverse, events;
	unsigned regions, curves;
};
thread_local Times sums {};
thread_local bool by_id = false;
thread_local bool validate_keys = false;

inline int64_t
elapsed (Tick::time_point start)
{
	return chrono::duration_cast<ns> (Tick::now () - start).count ();
}
} // namespace

// METHODS

namespace {
using Clips = vector<shared_ptr<AudioRegion>>;

string
xml (const AudioRegion& clip, bool ids)
{
	by_id = ids;
	XMLTree tree;
	tree.set_root (&clip.AudioRegion::state ());
	const string bytes = tree.write_buffer ();
	if (bytes.empty ()) {
		throw runtime_error ("Empty region XML");
	}
	return bytes;
}

size_t
check (const Clips& clips)
{
	FadeEventCache scope;
	validate_keys = true;
	size_t total = 0;
	for (auto const& clip : clips) {
		const auto reference = xml (*clip, false);
		if (reference != xml (*clip, true)) {
			throw runtime_error ("Changed region XML " + clip->name ());
		}
		total += reference.size ();
	}
	validate_keys = false;
	return total;
}

void
measure (const Clips& clips, int trial, bool ids)
{
	FadeEventCache scope;
	by_id = ids;
	sums = {};
	vector<unique_ptr<XMLNode>> nodes;
	nodes.reserve (clips.size ());
	const auto start = Tick::now ();
	for (auto const& clip : clips) {
		nodes.emplace_back (&clip->AudioRegion::state ());
	}
	const auto total = elapsed (start);
	if (sums.regions != clips.size () || !sums.curves || !sums.events) {
		throw runtime_error ("Missing local state instrumentation");
	}
	cout << "TRIAL " << trial << ' ' << ids << ' ' << sums.regions << ' ' << sums.curves
	     << ' ' << sums.properties << ' ' << sums.basic << ' ' << sums.envelope
	     << ' ' << sums.forward << ' ' << sums.inverse << ' ' << sums.events << ' ' << total << endl;
}

void
exercise (Session& session, unsigned count, int cycles)
{
	LocaleGuard guard;
	auto track = dynamic_pointer_cast<AudioTrack> (session.route_by_name ("Anna"));
	if (!track || session.naudiotracks () != 1 || session.sample_rate () != 48000) {
		throw runtime_error ("Unexpected session");
	}
	Clips clips;
	const auto regions = track->playlist ()->region_list ();
	for (auto const& r : *regions) {
		auto a = dynamic_pointer_cast<AudioRegion> (r);
		if (!a) throw runtime_error ("Expected audio regions");
		clips.push_back (a);
	}
	if (count != clips.size () || !count) throw runtime_error ("Unexpected region count");
	// Warm both paths. Timings exclude XML rendering and deallocation.
	measure (clips, -2, false);
	measure (clips, -1, true);
	for (int i = 0; i < cycles * 4; ++i) {
		measure (clips, i, ((i % 4 == 1) || (i % 4 == 2)) != bool ((i / 4) % 2));
	}
	cout << "Checking original clips" << endl;
	auto bytes = check (clips);
	cout << "Editing clips" << endl;
	track->playlist ()->freeze ();
	for (auto& clip : clips) {
		clip->set_fade_in (FadeFast, 320);
		clip->set_fade_out (FadeLinear, 550);
		clip->set_envelope_active (true);
		clip->envelope ()->add (timepos_t (samplepos_t (160)), .7, false, false);
		clip->set_scale_amplitude (.8f);
	}
	track->playlist ()->thaw ();
	cout << "Checking edited clips" << endl;
	const auto edited = check (clips);
	if (edited == bytes) throw runtime_error ("Fixture edits had no effect on XML size");
	cout << "IDENTICAL " << count << ' ' << bytes << ' ' << edited << endl;
}
} // namespace

int main (int argc, char** argv)
{
	if (argc != 4 || !ifstream (string (argv[1]) + "/.dawlab-stop-probe")) return 2;
	SessionUtils::init ();
	Session* session = SessionUtils::load_session (argv[1], "Base");
	if (!session) return 3;
	int rc = 0;
	try {
		exercise (*session, stoul (argv[2]), stoi (argv[3]));
	} catch (const exception& e) {
		cerr << e.what () << endl;
		rc = 1;
	}
	SessionUtils::unload_session (session);
	SessionUtils::cleanup ();
	return rc;
}
