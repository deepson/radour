// SPDX-License-Identifier: GPL-3.0-or-later
// Companion to fade_roundtrip.py. A private profile, Dummy and /job per case.
#include <fstream>
#include <glibmm/miscutils.h>
#include <iostream>
#include <iterator>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>

#include "common.h"
#include "pbd/unwind.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/butler.h"
#include "ardour/playlist.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/session_directory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "session_pending.h"

using namespace ARDOUR;
using namespace std;

namespace {
using Clips = vector<shared_ptr<AudioRegion>>;

void check (bool ok, const string& error)
{
	if (!ok) {
		throw runtime_error (error);
	}
}

void populate (Session& s, unsigned count)
{
	s.config.set_default_time_domain (Temporal::AudioTime);
	auto tracks = s.new_audio_track (1, 2, nullptr, 1, "Voice", PresentationInfo::max_order, Normal, false);
	check (tracks.size () == 1, "Cannot create Voice");
	auto playlist = tracks.front ()->playlist ();
	auto path = s.session_directory ().sound_path () + "/synthetic.wav";
	auto source = SourceFactory::createWritable (DataType::AUDIO, s, path, 48000);
	auto file = dynamic_pointer_cast<SndFileSource> (source);
	vector<Sample> samples (8192);
	for (int i = 0; i < int (samples.size ()); ++i) {
		samples[i] = (i % 511 - 255) / 512.f;
	}
	check (file && file->write (samples.data (), samples.size ()) == samplecnt_t (samples.size ()), "Short source");
	file->flush ();
	file->mark_immutable ();
	SourceList sources {source};
	playlist->freeze ();
	for (unsigned i = 0; i < count; ++i) {
		PBD::PropertyList props;
		props.add (Properties::name, "Clip " + to_string (i));
		props.add (Properties::start, timepos_t (7));
		props.add (Properties::length, timecnt_t (4096));
		auto region = RegionFactory::create (sources, props);
		check (!!region, "Cannot create clip");
		playlist->add_region (region, timepos_t (17 + samplepos_t (i) * 4800));
	}
	playlist->thaw ();
	s.set_session_extents (timepos_t (0), timepos_t (samplepos_t (count) * 4800));
}

// Snapshot real objects outside Playlist::checkpoint_state, so there is no
// FadeEventCache scope. Use the plain node writer, without packed fragments.
void direct (const Clips& clips, const string& label)
{
	XMLTree tree;
	auto root = new XMLNode ("Direct");
	tree.set_root (root);
	for (const auto& clip : clips) {
		root->add_child_nocopy (clip->get_state ());
	}
	check (PendingXML::write_pending (tree, label + ".xml"), "Cannot serialize uncached regions");
}

void copy_state (const string& from, const string& to)
{
	ifstream src ("Base/" + from, ios::binary);
	ofstream dst (to, ios::binary);
	dst << src.rdbuf ();
	dst.close ();
	check (src && dst, "Snapshot copy failed");
}

void save (Session& s, const Clips& clips, const string& label)
{
	direct (clips, label);
	check (!s.save_state ("Plain"), "Plain snapshot failed");
	copy_state ("Plain.ardour", label + ".plain");
	check (!s.save_state ("", true), "Pending snapshot failed");
	copy_state ("Base.pending", label + ".pending");
	check (!s.save_capture_state (), "Capture snapshot failed");
	copy_state ("Base.ardour", label + ".capture");
}

void edit (AudioRegion& r, unsigned profile)
{
	switch (profile) {
	case 0: // Unchanged amid edits.
		break;
	case 1: // Same text, different list IDs, flags and state.
		r.set_fade_out_active (false);
		r.fade_in ()->set_interpolation (Evoral::ControlList::Linear);
		r.fade_in ()->set_automation_state (Play);
		r.inverse_fade_out ()->set_automation_state (Write);
		break;
	case 2:
	case 3: {
		auto curve = r.fade_in ();
		check (curve->size () > 2, "Expected interior control point");
		auto it = next (curve->begin ());
		auto tick = (*it)->when.superclocks ();
		curve->modify (it, timepos_t::from_superclock (tick + (profile == 3)), profile == 2 ? .0625 : (*it)->value);
		break;
	}
	case 4:
		r.set_fade_in (FadeLinear, 773);
		r.set_fade_out (FadeSlow, 549);
		break;
	case 5:
		r.set_fade_in (FadeSymmetric, 921);
		r.set_fade_out (FadeConstantPower, 902);
		r.set_envelope_active (true);
		r.envelope ()->editor_add (timepos_t (160), .8125, false);
		r.set_scale_amplitude (.75f);
		break;
	case 6:
		r.inverse_fade_out ()->clear ();
		r.inverse_fade_out ()->set_automation_state (Write);
		break;
	case 7:
	case 8: {
		auto curve = r.inverse_fade_in ();
		unsigned const points = profile == 7 ? 64 : 65;
		curve->freeze ();
		curve->clear ();
		for (unsigned i = 0; i < points; ++i) {
			curve->fast_simple_add (timepos_t (samplepos_t (i * 320 / (points - 1))), 1. - i / double (points - 1));
		}
		curve->thaw ();
		curve->set_interpolation (Evoral::ControlList::Discrete);
		break;
	}
	case 9:
		r.extra_xml ("FadeProbe", true)->set_property ("note", string ("A & B <\"tail\">"));
		r.set_envelope_active (true);
		r.envelope ()->editor_add (timepos_t (257), 0., false);
		break;
	case 10:
		r.envelope ()->editor_add (timepos_t (113), 1., false);
		break;
	case 11:
		r.set_default_fade_in ();
		r.set_default_fade_out ();
		break;
	}
}

void exercise (Session& s, unsigned count, const string& stage)
{
	check (s.wait_for_auto_connect (), "AutoConnect timeout");
	// Stop all graph access before modifying real lists, including the
	// deliberately incomplete properties in the fallback-only snapshot.
	s.engine ().set_session (nullptr);
	s.butler ()->wait_until_finished ();
	auto track = dynamic_pointer_cast<AudioTrack> (s.route_by_name ("Voice"));
	check (track && s.naudiotracks () == 1, "Expected Voice");
	auto playlist = track->playlist ();
	Clips clips;
	auto regions = playlist->region_list ();
	for (const auto& region : *regions) {
		auto clip = dynamic_pointer_cast<AudioRegion> (region);
		check (clip && clip->first_sample () == 17 + samplepos_t (clips.size ()) * 4800, "Invalid region order");
		clips.push_back (clip);
	}
	check (clips.size () == count, "Region count changed");
	if (stage != "create") {
		direct (clips, stage);
		return;
	}
	playlist->freeze ();
	for (const auto& clip : clips) {
		clip->set_fade_in (FadeConstantPower, 320);
		clip->set_fade_out (FadeFast, 550);
	}
	playlist->thaw ();
	save (s, clips, "initial");
	clips[4]->set_default_envelope ();
	clips[5]->envelope ()->clear ();
	{
		// Constructors always supply inverse curves. Limit this private
		// observer fixture to one snapshot and restore before editing.
		PBD::Unwinder<shared_ptr<AutomationList>> missing (clips[1]->_inverse_fade_out._current, nullptr);
		PBD::Unwinder<bool> default_in (clips[2]->_default_fade_in._current, true);
		PBD::Unwinder<bool> default_out (clips[3]->_default_fade_out._current, true);
		save (s, clips, "fallback");
	}
	for (unsigned i : {4u, 5u}) {
		clips[i]->envelope ()->copy_events (*clips[0]->envelope ());
	}
	playlist->freeze ();
	for (unsigned i = 0; i < clips.size (); ++i) {
		edit (*clips[i], i % 12);
	}
	playlist->thaw ();
	save (s, clips, "edited");
}
} // namespace

int main (int argc, char** argv)
{
	if (argc != 3 || Glib::get_current_dir () != "/job" || !ifstream (".synthetic-fades")) {
		return 2;
	}
	string const stage = argv[1];
	if (stage != "create" && stage != "standard" && stage != "capture" && stage != "recovery") {
		return 2;
	}
	SessionUtils::init ();
	Session* s = nullptr;
	int rc = 0;
	try {
		auto const count = stoul (argv[2]);
		check (count >= 12, "All twelve edit profiles required");
		Config->set_setup_sidechain (false);
		Config->set_input_auto_connect (ManualConnect);
		Config->set_output_auto_connect (ManualConnect);
		auto engine = AudioEngine::create ();
		check (!!engine->set_backend ("None (Dummy)", "Unit-Test", ""), "Dummy missing");
		check (!engine->set_device_name ("Silence") && !engine->set_sample_rate (48000)
		       && !engine->set_buffer_size (512) && !engine->start (), "Cannot start Dummy");
		BusProfile profile;
		profile.master_out_channels = 2;
		unsigned requests = 0;
		PBD::ScopedConnection recovery;
		Session::AskAboutPendingState.connect_same_thread (recovery, [&requests] { ++requests; return 1; });
		s = new Session (*engine, "/job/Base", stage == "standard" ? "Plain" : "Base", stage == "create" ? &profile : nullptr);
		engine->set_session (s);
		check (requests == unsigned (stage == "recovery"), "Wrong recovery decision");
		if (stage == "create") {
			populate (*s, count);
		}
		exercise (*s, count, stage);
		cout << "PASS " << stage << endl;
	} catch (const exception& e) {
		cerr << "Fade test: " << e.what () << endl;
		rc = 1;
	}
	if (s) {
		SessionUtils::unload_session (s);
	}
	SessionUtils::cleanup ();
	return rc;
}
