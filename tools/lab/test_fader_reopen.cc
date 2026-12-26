// SPDX-License-Identifier: GPL-3.0-or-later
// Run via test_fader_reopen.py. Each invocation gets a fresh process and HOME.
#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <iomanip>
#include <iostream>
#include <map>
#include <stdexcept>
#include <vector>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "dub_gain.h"
#include "test_ui.h"

using namespace ARDOUR;
using namespace Temporal;
using TrackPtr = std::shared_ptr<AudioTrack>;
using Knots = std::map<int, double>;

namespace {

constexpr double manual = .37654321;
constexpr double playing = .625;
constexpr int length = 15000;
constexpr int start = 513;
constexpr int finish = 6439;
constexpr int inner = 1751;
constexpr int last = 3713;

#define CHECK(x) do { if (!(x)) throw std::runtime_error (std::string ("line ") + std::to_string (__LINE__) + ": " #x); } while (0)

void
near (double got, double expected, double tolerance, int sample)
{
	if (!std::isfinite (got) || std::abs (got - expected) > tolerance) {
		std::cerr << std::setprecision (15) << "sample " << sample << " got " << got << " expected " << expected << std::endl;
		throw std::runtime_error ("value mismatch");
	}
}

// Rates in Hz and durations in tenths of a millisecond. Both inner
// shoulders lie on the outer plateau, so their levels are known in dB.
Knots
reference (int rate, bool linear, int edits)
{
	auto samples = [rate] (int tenths) { return (rate * tenths + 5000) / 10000; };
	double const base = linear ? playing : manual;
	Knots k;
	if (linear) {
		k = {{0, base}, {length, base}};
	}
	if (edits > 0) {
		double const high = base * std::pow (10., 4.5 / 20.);
		k[start] = k[finish] = base;
		k[start + samples (37)] = k[finish - samples (73)] = high;
		if (edits == 2) {
			k[inner] = k[last] = high;
			k[inner + samples (13)] = k[last - samples (46)] = base * std::pow (10., -3. / 20.);
		}
	}
	return k;
}

double
at (Knots const& k, int x, bool linear, double upper)
{
	auto b = k.lower_bound (x);
	if (b == k.end ()) {
		return k.rbegin ()->second;
	}
	if (b == k.begin () || b->first == x) {
		return b->second;
	}
	auto a = std::prev (b);
	double const f = double (x - a->first) / (b->first - a->first);
	if (linear || a->second == b->second) {
		return a->second * (1. - f) + b->second * f;
	}
	// Inverse fader law, expressed in octaves. Independent of ControlList
	// and of the planner. Ardour adds 1e-7 before taking the logarithm.
	auto pos = [upper] (double v) { return std::pow (32. + std::log2 ((v + 1.e-7) * 2. / upper), 8); };
	return upper * .5 * std::exp2 (std::pow (pos (a->second) * (1. - f) + pos (b->second) * f, .125) - 32.);
}

TrackPtr
track (Session& s, std::string const& name)
{
	auto t = std::dynamic_pointer_cast<AudioTrack> (s.route_by_name (name));
	CHECK (t);
	return t;
}

std::shared_ptr<AudioRegion>
clip (Session& s)
{
	auto regions = track (s, "Voice")->playlist ()->region_list ();
	CHECK (regions->size () == 1);
	auto r = std::dynamic_pointer_cast<AudioRegion> (regions->front ());
	CHECK (r && r->first_sample () == 113 && r->length_samples () == length);
	return r;
}

void
verify (Session& s, int edits, bool scaled, bool muted, double expected_manual = manual)
{
	auto r = clip (s);
	CHECK (!r->envelope_active () && r->muted () == muted);
	CHECK (r->scale_amplitude () == (scaled ? .75f : 1.f));
	for (bool linear : {false, true}) {
		auto g = track (s, linear ? "Guide" : "Voice")->gain_control ();
		auto list = g->alist ();
		auto const k = reference (s.sample_rate (), linear, edits);
		CHECK (list->time_domain () == AudioTime && list->size () == k.size ());
		CHECK (list->interpolation () == (linear ? Evoral::ControlList::Linear : Evoral::ControlList::Exponential));
		CHECK (g->automation_state () == (k.empty () ? Off : Play));
		if (k.empty ()) {
			near (g->get_save_value (), expected_manual, 1.e-12, -1);
			near (g->get_value (), expected_manual, 1.e-12, -1);
			continue;
		}
		auto i = k.begin ();
		for (auto* p : list->events ()) {
			CHECK (p->when == timepos_t (i->first));
			near (p->value, i->second, 1.e-8, i->first);
			++i;
		}
		for (int x = 0; x <= length; ++x) {
			near (list->eval (timepos_t (x)), at (k, x, linear, g->upper ()), 4.e-7, x);
		}
		// Prime the actual scalar before saving and before Undo. A stale
		// automated value cannot accidentally pass the manual check.
		g->automation_run (2500, 128);
		near (g->get_value (), at (k, 2500, linear, g->upper ()), 4.e-7, 2500);
	}
}

// Use the block convention in Route/Amp. Compare to the sample grid and
// also probe an inclusive endpoint to isolate any vector timing offset.
bool
blocks (Session& s, int edits, char const* label, std::vector<float>* capture = nullptr)
{
	auto g = track (s, "Guide")->gain_control ();
	auto k = reference (s.sample_rate (), true, edits);
	int different = 0;
	double worst = 0.;
	double stretched = 0.;
	int index = -1;
	int block = 0;
	double boundary = 0.;
	for (int n : {64, 128, 257}) {
		std::vector<float> buffer (n);
		for (int x = 0; x < finish + n; x += n) {
			CHECK (g->get_masters_curve (x, x + n, buffer.data (), n));
			if (capture) {
				capture->insert (capture->end (), buffer.begin (), buffer.end ());
			}
			for (int i = 0; i < n; ++i) {
				// For the linear track the alternative inclusive convention
				// advances i/(n-1) of a sample beyond the sample-grid time.
				double const a = at (k, x + i, true, g->upper ());
				double const b = at (k, x + i + 1, true, g->upper ());
				double const error = std::abs (buffer[i] - a);
				stretched = std::max (stretched, std::abs (buffer[i] - (a + (b - a) * i / (n - 1))));
				if (n == 257 && x + i == start) {
					boundary = buffer[i];
				}
				CHECK (std::isfinite (error));
				different += error > 4.e-7;
				if (error > worst) {
					worst = error;
					index = x + i;
					block = n;
				}
			}
			if (!different) {
				continue;
			}
			CHECK (g->get_masters_curve (x, x + n - 1, buffer.data (), n));
			for (int i = 0; i < n; ++i) {
				near (buffer[i], at (k, x + i, true, g->upper ()), 4.e-7, x + i);
			}
		}
	}
	std::cout << label << " blocks differing=" << different << " max=" << worst << " at=" << index
	          << " n=" << block << " sample513(n=257)=" << std::setprecision (9) << boundary
	          << " inclusive-model-max=" << stretched << std::endl;
	// Allow one superclock tick of rounding on the steepest shoulder.
	CHECK (!different || stretched < 5.e-6);
	return different != 0;
}

void
change (Session& s, bool boost)
{
	using namespace Dubbing;
	GainBatch batch ({boost ? GainBatch::Range (start, finish) : GainBatch::Range (inner, last)}, s.sample_rate (),
	                 boost ? GainSettings {4.5, 3.7, 7.3} : GainSettings {-7.5, 1.3, 4.6});
	batch.collect_fader (track (s, "Voice"));
	batch.collect_fader (track (s, "Guide"));
	CHECK (batch.current () && batch.size () == 2 && !batch.skipped && !batch.limited);
	s.begin_reversible_command (boost ? "Boost" : "Cut");
	batch.apply (s);
	s.commit_reversible_command ();
}

void
ordinary (Session& s, std::string const& label)
{
	auto r = clip (s);
	s.begin_reversible_command (label);
	r->clear_changes ();
	if (label == "Region scale") {
		r->set_scale_amplitude (.75f);
	} else {
		r->set_muted (true);
	}
	s.add_command (new PBD::StatefulDiffCommand (r));
	s.commit_reversible_command ();
}

bool
create (Session& s, std::string const& dir)
{
	for (auto name : {"Voice", "Guide"}) {
		auto tracks = s.new_audio_track (1, 2, nullptr, 1, name, PresentationInfo::max_order);
		CHECK (tracks.size () == 1);
		CHECK (tracks.front ()->name () == name || tracks.front ()->set_name (name));
	}
	auto voice = track (s, "Voice");
	auto file = std::dynamic_pointer_cast<SndFileSource> (SourceFactory::createWritable (
	    DataType::AUDIO, s, dir + "/voice.wav", s.sample_rate ()));
	CHECK (file);
	std::vector<Sample> samples (length, .125f);
	CHECK (file->write (samples.data (), length) == length);
	file->flush ();
	PBD::PropertyList props;
	props.add (Properties::name, std::string ("Line"));
	props.add (Properties::start, timepos_t (0));
	props.add (Properties::length, timecnt_t (length));
	voice->playlist ()->add_region (RegionFactory::create (file, props), timepos_t (113));
	voice->gain_control ()->set_value (manual, PBD::Controllable::NoGroup);
	auto g = track (s, "Guide")->gain_control ();
	auto list = g->alist ();
	list->set_interpolation (Evoral::ControlList::Linear);
	g->set_automation_state (Play);
	// Control experiment: no GainBatch involved.
	for (auto const& p : reference (s.sample_rate (), true, 1)) {
		list->fast_simple_add (timepos_t (p.first), p.second);
	}
	std::vector<float> control, edited;
	bool const baseline = blocks (s, 1, "hand-built", &control);
	list->clear ();
	for (auto const& p : reference (s.sample_rate (), true, 0)) {
		list->fast_simple_add (timepos_t (p.first), p.second);
	}
	CHECK (!s.undo_depth ());
	verify (s, 0, false, false);
	change (s, true);
	verify (s, 1, false, false);
	CHECK (blocks (s, 1, "Boost", &edited) == baseline);
	CHECK (control == edited);
	ordinary (s, "Region scale");
	change (s, false);
	ordinary (s, "Mute");
	verify (s, 2, true, true);
	CHECK (s.undo_depth () == 4 && !s.redo_depth ());
	CHECK (!s.save_state (""));
	return baseline;
}

bool
reopen (Session& s, std::string const& phase)
{
	bool const branched = phase == "verify";
	CHECK (!s.restore_history (""));
	if (phase == "manual") {
		// PBD::Controllable::set_state reads the ordinary XML scalar
		// through float. Only this last reload uses the float reference.
		const double stored = static_cast<float> (manual);
		CHECK (s.undo_depth () == 1 && s.next_undo () == "Region scale" && !s.redo_depth ());
		verify (s, 0, true, false, stored);
		s.undo (1);
		verify (s, 0, false, false, stored);
		s.redo (1);
		verify (s, 0, true, false, stored);
		CHECK (!s.save_state (""));
		return false;
	}
	std::vector<std::string> const labels = branched ? std::vector<std::string> {"Boost", "Region scale", "Branch mute"}
	                                                 : std::vector<std::string> {"Boost", "Region scale", "Cut", "Mute"};
	auto check = [&] (size_t depth) {
		CHECK (s.undo_depth () == depth && s.redo_depth () == labels.size () - depth);
		if (depth) {
			CHECK (s.next_undo () == labels[depth - 1]);
		}
		if (depth < labels.size ()) {
			CHECK (s.next_redo () == labels[depth]);
		}
		verify (s, depth == 0 ? 0 : (!branched && depth >= 3 ? 2 : 1), depth >= 2, depth == labels.size ());
	};
	check (labels.size ());
	bool const diff = blocks (s, branched ? 1 : 2, phase.c_str ());
	if (phase == "branch") {
		s.undo (2);
		check (2);
		ordinary (s, "Branch mute");
		CHECK (!s.redo_depth () && s.undo_depth () == 3);
		verify (s, 1, true, true);
	} else {
		for (size_t i = labels.size (); i; --i) {
			s.undo (1);
			check (i - 1);
		}
		for (size_t i = 1; i <= labels.size (); ++i) {
			s.redo (1);
			check (i);
		}
	}
	if (branched) {
		// Commit an ordinary change after reverting all automation.
		// The next process must reload the restored manual scalar from
		// session XML without a DubGainUndo command to repair it.
		s.undo (labels.size ());
		check (0);
		ordinary (s, "Region scale");
		CHECK (!s.redo_depth () && s.undo_depth () == 1);
		verify (s, 0, true, false);
	}
	CHECK (!s.save_state (""));
	return diff;
}

} // namespace

int main (int argc, char** argv)
{
	try {
		CHECK (argc == 4 && ARDOUR::init (true, ""));
		Temporal::reset ();
		std::string const dir = argv[1], phase = argv[3];
		int const rate = std::stoi (argv[2]);
		bool diff;
		{
			TestUI ui;
			auto engine = AudioEngine::instance ();
			CHECK (engine && engine->set_backend ("None (Dummy)", "Fader reopen", ""));
			Config->set_save_history (true);
			Config->set_history_depth (32);
			Config->set_saved_history_depth (32);
			CHECK (!engine->set_sample_rate (rate) && !engine->start ());
			{
				BusProfile profile;
				profile.master_out_channels = 2;
				Session s (*engine, dir, "Fader", phase == "write" ? &profile : nullptr);
				CHECK (s.sample_rate () == rate);
				diff = phase == "write" ? create (s, dir) : reopen (s, phase);
			}
			engine->stop ();
		}
		ARDOUR::cleanup ();
		std::cout << "PASS scalar curve and history " << rate << " " << phase << std::endl;
		return diff ? 42 : 0;
	} catch (std::exception const& e) {
		std::cerr << "FAIL " << e.what () << std::endl;
		// The engine may still have active threads on an exceptional path.
		// Do not run process-global destructors while they are in use.
		std::_Exit (1);
	}
}
