/* SPDX-License-Identifier: GPL-3.0-or-later
 * python3 tools/lab/test_dub_gain.py after building libardour and Dummy.
 */
#include <cmath>
#include <cstring>
#include <iostream>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/playlist_factory.h"
#include "ardour/rc_configuration.h"
#include "ardour/region_factory.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "dub_gain.h"
#include "test_ui.h"

/* Keep Waf's NDEBUG setting for ABI-sensitive Ardour headers. */
#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
using namespace Temporal;
using Dubbing::GainBatch;

static void
near (double got, double expected)
{
	if (!std::isfinite (got) || std::abs (got - expected) > 0.00001) {
		std::cerr << "Expected " << expected << ", got " << got << std::endl;
		std::abort ();
	}
}

static std::vector<Sample>
read_audio (AudioRegion& r)
{
	std::vector<Sample> samples (r.length_samples ()), mix (samples.size ()), gain (samples.size ());
	assert (r.read_at (samples.data (), mix.data (), gain.data (), r.first_sample (), r.length_samples ()) == r.length_samples ());
	return samples;
}

static void
exercise (Session& session, std::string const& dir)
{
	auto playlist = PlaylistFactory::create (DataType::AUDIO, session, "Spoken");
	auto other = PlaylistFactory::create (DataType::AUDIO, session, "Double");
	auto source = SourceFactory::createWritable (DataType::AUDIO, session, dir + "/voice.wav", session.sample_rate ());
	auto file = std::dynamic_pointer_cast<SndFileSource> (source);
	assert (file);
	std::vector<Sample> pcm (48000, 0.25f);
	assert (file->write (pcm.data (), pcm.size ()) == static_cast<samplecnt_t> (pcm.size ()));

	auto add = [&] (std::shared_ptr<Playlist> const& pl, samplepos_t start, char const* name) {
		PBD::PropertyList props;
		props.add (Properties::name, std::string (name));
		props.add (Properties::start, timepos_t (500));
		props.add (Properties::length, timecnt_t (12000));
		auto region = std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (source, props));
		assert (region);
		pl->add_region (region, timepos_t (start));
		assert (region->first_sample () == start && region->length_samples () == 12000);
		return region;
	};
	auto a = add (playlist, 2000, "A");
	auto b = add (playlist, 14000, "B");
	auto c = add (other, 4000, "C");
	auto locked = add (other, 9000, "Locked");
	locked->set_locked (true);
	auto inactive = add (other, 12000, "Disabled curve");
	assert (inactive->envelope ()->editor_add (timepos_t (1100), 0.35, false));
	assert (!inactive->envelope_active ());
	a->set_scale_amplitude (0.8f);
	a->set_envelope_active (true);
	auto env = a->envelope ();
	assert (env->editor_add (timepos_t (1000), 0.7, false));
	assert (env->editor_add (timepos_t (2120), 0.9, false));
	assert (env->editor_add (timepos_t (3000), 0.65, false));
	assert (env->editor_add (timepos_t (7500), 0.8, false));
	auto at = [&] (samplepos_t t) { return env->eval (timepos_t (t)); };
	auto const before = read_audio (*a);
	double const edge = at (2000);
	double const plateau = at (2240);
	double const gap = at (6500);
	size_t const n = env->size ();
	std::unique_ptr<XMLNode> in (&a->fade_in ()->get_state ());
	std::unique_ptr<XMLNode> out (&a->fade_out ()->get_state ());
	uint32_t const depth = session.undo_depth ();

	/* Nonzero region position and source offset. Merge overlapping selections
	 * once. The second interval spans the cut between A and B. */
	GainBatch batch ({{10000, 16000}, {4000, 6500}, {5000, 7000}}, 48000, true);
	batch.collect (playlist);
	batch.collect (playlist);
	assert (!batch.layers && batch.size () == 2);
	batch.collect (other);
	assert (batch.layers && batch.skipped == 2 && batch.size () == 3 && batch.current ());
	assert (session.undo_depth () == depth && env->size () == n);
	assert (!b->envelope_active () && !c->envelope_active ());

	session.begin_reversible_command ("Phrase +1");
	batch.apply (session);
	session.commit_reversible_command ();
	assert (session.undo_depth () == depth + 1);
	double const factor = std::pow (10., .05);
	assert (b->envelope_active () && c->envelope_active ());
	assert (!locked->envelope_active () && !inactive->envelope_active ());
	near (inactive->envelope ()->eval (timepos_t (1100)), 0.35);
	near (at (1000), 0.7);
	near (at (2000), edge);
	near (at (2120), 0.9 * std::sqrt (factor));
	near (at (2240), plateau * factor);
	near (at (3000), 0.65 * factor);
	near (at (6500), gap);
	near (at (12000), factor);
	near (b->envelope ()->eval (timepos_t (0)), factor);
	near (b->envelope ()->eval (timepos_t (2000)), 1.0);
	auto const after = read_audio (*a);
	near (after[1000], before[1000]);
	near (after[3000], before[3000] * factor);
	near (after[6500], before[6500]);
	assert (*in == *std::unique_ptr<XMLNode> (&a->fade_in ()->get_state ()));
	assert (*out == *std::unique_ptr<XMLNode> (&a->fade_out ()->get_state ()));
	assert (a->first_sample () == 2000 && a->length_samples () == 12000 && a->start ().samples () == 500);
	near (a->scale_amplitude (), 0.8);
	size_t const with_guards = env->size ();
	session.undo (1);
	assert (env->size () == n && !b->envelope_active () && !c->envelope_active ());
	near (at (3000), 0.65);
	near (read_audio (*a)[3000], before[3000]);
	session.redo (1);
	assert (env->size () == with_guards && b->envelope_active () && c->envelope_active ());
	near (at (3000), 0.65 * factor);
	near (read_audio (*a)[3000], after[3000]);

	GainBatch lower ({{4000, 7000}}, 48000, false);
	lower.collect (playlist);
	assert (lower.size () == 1 && !lower.layers);
	session.begin_reversible_command ("Phrase -1");
	lower.apply (session);
	session.commit_reversible_command ();
	near (at (3000), 0.65);
	near (at (2120), 0.9);
	assert (env->size () == with_guards);

	GainBatch tiny ({{9000, 9020}}, 48000, false);
	tiny.collect (playlist);
	assert (tiny.size () == 1 && tiny.current ());
	a->set_locked (true);
	assert (!tiny.current ());
	a->set_locked (false);
	assert (env->editor_add (timepos_t (7010), 1.99, false));
	assert (!tiny.current ());
	GainBatch limit ({{9000, 9020}}, 48000, true);
	limit.collect (playlist);
	assert (limit.limited && limit.size () == 1);
	session.begin_reversible_command ("Short phrase");
	limit.apply (session);
	session.commit_reversible_command ();
	near (at (7010), 2.);
	session.undo (1);
	near (at (7010), 1.99);

	/* Same playlist, two editable takes. Planning or declining the dialog
	 * must not activate either curve. Confirmed edits affect both layers. */
	auto takes = PlaylistFactory::create (DataType::AUDIO, session, "Takes");
	auto first = add (takes, 1000, "Take 1");
	auto second = add (takes, 8000, "Take 2");
	GainBatch stacked ({{9000, 10000}}, 48000, false);
	stacked.collect (takes);
	assert (stacked.layers && stacked.size () == 2 && stacked.current ());
	assert (!first->envelope_active () && !second->envelope_active ());
	session.begin_reversible_command ("Two takes");
	stacked.apply (session);
	session.commit_reversible_command ();
	near (first->envelope ()->eval (timepos_t (8500)), 1. / factor);
	near (second->envelope ()->eval (timepos_t (1500)), 1. / factor);
	session.undo (1);
	assert (!first->envelope_active () && !second->envelope_active ());
	session.redo (1);
	assert (first->envelope_active () && second->envelope_active ());

	GainBatch outside ({{0, 1000}, {20000, 23000}}, 48000, false);
	outside.collect (takes);
	assert (!outside.layers && !outside.size ());

	/* Cut exactly halfway through a 10 ms shoulder at 48 kHz. A muted
	 * neighbour is a confirmation case even without an overlap. */
	auto stitched = PlaylistFactory::create (DataType::AUDIO, session, "Cut");
	auto left = add (stitched, 1000, "Left");
	auto right = add (stitched, 13000, "Right");
	GainBatch cut ({{12760, 13720}}, 48000, Dubbing::GainSettings {4., 10., 2.5});
	right->set_muted (true);
	cut.collect (stitched);
	assert (cut.layers && cut.size () == 2 && cut.current ());
	right->set_muted (false);
	assert (!cut.current ());
	right->set_muted (true);
	assert (cut.current ());
	session.begin_reversible_command ("Fade across cut");
	cut.apply (session);
	session.commit_reversible_command ();
	auto const last = left->envelope ()->back ();
	auto const distance = last->when.samples () - 11760;
	assert (distance == 239 || distance == 240);
	near (last->value, std::pow (10., 0.2 * distance / 480.));
	near (right->envelope ()->eval (timepos_t (0)), std::pow (10., 0.1));
	near (right->envelope ()->eval (timepos_t (240)), std::pow (10., 0.2));
	near (right->envelope ()->eval (timepos_t (600)), std::pow (10., 0.2));
	near (right->envelope ()->eval (timepos_t (720)), 1.);
	session.undo (1);
	assert (!left->envelope_active () && !right->envelope_active () && right->muted ());

	/* A reloaded region ends at length - 1. A freshly created default
	 * envelope can instead have its sentinel at length. Neither needs
	 * another terminal point when editing an interior phrase. */
	auto music = PlaylistFactory::create (DataType::AUDIO, session, "Music");
	auto flat = add (music, 1000, "Etude");
	flat->set_scale_amplitude (0.4f);
	auto curve = flat->envelope ();
	for (samplepos_t const terminal : {11999, 12000}) {
		curve->clear ();
		curve->fast_simple_add (timepos_t (0), 1.);
		curve->fast_simple_add (timepos_t (terminal), 1.);
		assert (curve->interpolation () == Evoral::ControlList::Exponential);
		assert (!flat->envelope_active ());
		auto const original = read_audio (*flat);
		std::unique_ptr<XMLNode> original_curve (&curve->get_state ());
		GainBatch neutral ({{3000, 8000}}, 48000, true);
		neutral.collect (music);
		assert (neutral.size () == 1 && neutral.current ());
		session.begin_reversible_command ("Neutral +1");
		neutral.apply (session);
		session.commit_reversible_command ();
		auto verify = [&] {
			assert (curve->eval (timepos_t (2000)) == 1.);
			assert (curve->eval (timepos_t (7000)) == 1.);
			assert (std::abs (curve->eval (timepos_t (2240)) - factor) < 1e-14);
			assert (std::abs (curve->eval (timepos_t (6760)) - factor) < 1e-14);
			assert (curve->size () == 6 && curve->back ()->when == timepos_t (terminal));
			auto const edited = read_audio (*flat);
			assert (!std::memcmp (original.data (), edited.data (), 2000 * sizeof (Sample)));
			assert (!std::memcmp (original.data () + 7000, edited.data () + 7000, 5000 * sizeof (Sample)));
			assert (edited[4000] > original[4000]);
		};
		verify ();
		session.undo (1);
		assert (!flat->envelope_active () && curve->size () == 2 && read_audio (*flat) == original);
		assert (*original_curve == *std::unique_ptr<XMLNode> (&curve->get_state ()));
		session.redo (1);
		verify ();
		session.undo (1);
		assert (*original_curve == *std::unique_ptr<XMLNode> (&curve->get_state ()));

		/* The last playable sample is length - 1 for both conventions.
		 * Two adjacent one-sample spans merge before the size check. */
		GainBatch tail ({{12998, 12999}, {12999, 13000}}, 48000, false);
		assert (tail.has_ranges ());
		tail.collect (music);
		assert (tail.size () == 1);
		session.begin_reversible_command ("Last sample");
		tail.apply (session);
		session.commit_reversible_command ();
		assert (curve->back ()->when == timepos_t (terminal));
		assert (curve->eval (timepos_t (11998)) == 1.);
		assert (std::abs (curve->eval (timepos_t (11999)) - 1. / factor) < 1e-14);
		if (terminal == 12000) {
			assert (curve->back ()->value == 1.);
		}
		session.undo (1);
		assert (*original_curve == *std::unique_ptr<XMLNode> (&curve->get_state ()));
	}

	/* A single sample has no interior control point. Two samples have one.
	 * A one-sample selection must not introduce anchors in another edit. */
	auto const history = session.undo_depth ();
	GainBatch single ({{4000, 4001}}, 48000, true);
	single.collect (music);
	assert (!single.has_ranges () && !single.size () && session.undo_depth () == history);
	auto const baseline = read_audio (*flat);
	GainBatch pair ({{4000, 4001}, {6000, 6002}}, 48000, true);
	pair.collect (music);
	assert (pair.size () == 1);
	session.begin_reversible_command ("Two samples");
	pair.apply (session);
	session.commit_reversible_command ();
	assert (curve->size () == 5);
	assert (curve->eval (timepos_t (5000)) == 1.);
	assert (std::abs (curve->eval (timepos_t (5001)) - factor) < 1e-14);
	assert (curve->eval (timepos_t (5002)) == 1.);
	auto const two_samples = read_audio (*flat);
	assert (!std::memcmp (baseline.data (), two_samples.data (), 5000 * sizeof (Sample)));
	assert (two_samples[5001] > baseline[5001]);
	assert (!std::memcmp (baseline.data () + 5002, two_samples.data () + 5002, 6998 * sizeof (Sample)));
	session.undo (1);
	assert (!flat->envelope_active () && curve->size () == 2);
}

static void
commit (Session& session, GainBatch& batch)
{
	auto const depth = session.undo_depth ();
	assert (batch.size () && batch.current ());
	session.begin_reversible_command ("Range gain");
	batch.apply (session);
	session.commit_reversible_command ();
	assert (session.undo_depth () == depth + 1);
}

static void
exercise_faders (Session& session, std::string const& dir, std::string& id)
{
	auto tracks = session.new_audio_track (1, 2, nullptr, 2, "Voice", PresentationInfo::max_order);
	assert (tracks.size () == 2);
	auto track = tracks.front ();
	auto other = tracks.back ();
	id = track->id ().to_s ();
	auto gain = track->gain_control ();
	auto env = gain->alist ();
	auto curve = other->gain_control ()->alist ();
	assert (env->empty () && gain->automation_state () == Off);
	gain->set_value (0.5, PBD::Controllable::NoGroup);
	near (gain->get_value (), 0.5);
	auto const rate = session.sample_rate ();
	auto const a = std::llround (rate * 0.01);
	auto const b = std::llround (rate * 0.02);
	Dubbing::GainSettings settings {-6., 10., 20.};
	double const factor = std::pow (10., -0.3);
	auto at = [&] (int t) { return env->eval (timepos_t (t)); };
	auto const depth = session.undo_depth ();
	for (auto bad : {Dubbing::GainSettings {0.}, Dubbing::GainSettings {1., -1.},
	                 Dubbing::GainSettings {NAN}, Dubbing::GainSettings {2., 1., INFINITY}}) {
		GainBatch invalid ({{2000, 10000}}, rate, bad);
		invalid.collect_fader (track);
		assert (!invalid.size () && !invalid.has_ranges ());
	}

	/* Nothing is activated or written while a confirmation is pending. */
	GainBatch stale ({{2000, 10000}}, rate, settings);
	stale.collect_fader (track);
	assert (stale.current () && stale.size () == 1 && env->empty ());
	gain->set_value (0.6, PBD::Controllable::NoGroup);
	assert (!stale.current ());
	gain->set_value (0.5, PBD::Controllable::NoGroup);
	for (auto mode : {Touch, Latch, Write}) {
		env->set_automation_state (mode);
		GainBatch busy ({{2000, 10000}}, rate, settings);
		busy.collect_fader (track);
		assert (!stale.current () && busy.skipped && !busy.size ());
	}
	env->set_automation_state (Off);
	env->set_in_write_pass (true);
	assert (!stale.current ());
	env->set_in_write_pass (false);
	assert (stale.current ());
	other->gain_control ()->set_value (0.7, PBD::Controllable::NoGroup);
	curve->fast_simple_add (timepos_t (0), 0.4);
	GainBatch disabled ({{2000, 10000}}, rate, settings);
	disabled.collect_fader (other);
	assert (disabled.skipped && !disabled.size () && curve->automation_state () == Off);
	curve->clear ();
	assert (depth == session.undo_depth ());

	GainBatch both ({{2000, 8500}, {4000, 10000}}, rate, settings);
	both.collect_fader (track);
	both.collect_fader (track);
	both.collect_fader (other);
	assert (both.size () == 2);
	commit (session, both);
	assert (env->automation_state () == Play && curve->automation_state () == Play);
	assert (env->size () == 4 && curve->size () == 4);
	near (at (1999), 0.5);
	near (at (2000), 0.5);
	near (at (2000 + a), 0.5 * factor);
	near (at (10000 - b), 0.5 * factor);
	near (at (10000), 0.5);
	near (at (25000), 0.5);
	near (curve->eval (timepos_t (5000)), 0.7 * factor);
	float samples[128];
	assert (gain->get_masters_curve (5000, 5128, samples, 128));
	for (float x : samples) {
		near (x, 0.5 * factor);
	}
	gain->automation_run (5000, 128);
	near (gain->get_value (), 0.5 * factor);
	session.undo (1);
	assert (env->empty () && curve->empty () && gain->automation_state () == Off);
	near (gain->get_value (), 0.5);
	near (other->gain_control ()->get_value (), 0.7);
	session.redo (1);
	assert (gain->automation_state () == Play);
	near (at (5000), 0.5 * factor);

	/* An interior reset must not delete user knots or touch either side. */
	auto const old = std::unique_ptr<XMLNode> (&env->get_state ());
	GainBatch reset ({{4000, 8000}}, rate, Dubbing::GainSettings {0., 0., 0., true});
	reset.collect_fader (track);
	commit (session, reset);
	near (at (4000), 0.5 * factor);
	near (at (4001), 1.);
	near (at (7999), 1.);
	near (at (8000), 0.5 * factor);
	near (at (11000), 0.5);
	session.undo (1);
	assert (*old == *std::unique_ptr<XMLNode> (&env->get_state ()));
	session.undo (1);
	assert (env->empty () && gain->automation_state () == Off);

	/* Domain conversion must not move existing points, including sub-sample
	 * knots just before a boundary. */
	curve->set_interpolation (Evoral::ControlList::Linear);
	curve->set_automation_state (Play);
	auto const guard = timepos_t::from_superclock (timepos_t (2000).val () - 1);
	curve->fast_simple_add (timepos_t (0), 0.2);
	curve->fast_simple_add (guard, 0.45);
	curve->fast_simple_add (timepos_t (5000), 0.75);
	curve->fast_simple_add (timepos_t (13000), 0.35);
	auto const slope = std::unique_ptr<XMLNode> (&curve->get_state ());
	double const right = curve->eval (timepos_t (11000));
	GainBatch linear ({{2000, 10000}}, rate, settings);
	linear.collect_fader (other);
	commit (session, linear);
	near (curve->eval (guard), 0.45);
	near (curve->eval (timepos_t (5000)), 0.75 * factor);
	near (curve->eval (timepos_t (11000)), right);
	session.undo (1);
	assert (*slope == *std::unique_ptr<XMLNode> (&curve->get_state ()));
	/* Independent point-by-point oracle. All selected spans are long
	 * enough for both shoulders. Compare the union, original timestamps
	 * and exact values outside it, without using the planner's windows. */
	for (auto style : {Evoral::ControlList::Linear, Evoral::ControlList::Exponential}) {
		curve->clear ();
		assert (curve->set_interpolation (style));
		std::map<samplepos_t, double> reference;
		for (int i = 0; i <= 160; ++i) {
			double const value = (i % 19 == 0) ? 0. : 0.2 + ((i * 13) % 70) / 100.;
			reference[i * 100] = value;
			curve->fast_simple_add (timepos_t (i * 100), value);
		}
		auto const original = std::unique_ptr<XMLNode> (&curve->get_state ());
		for (bool reset : {false, true}) {
			GainBatch change ({{10500, 14000}, {2500, 7500}, {1500, 3000}}, rate,
			                  Dubbing::GainSettings {3.5, 10., 20., reset});
			change.collect_fader (other);
			commit (session, change);
			for (auto const* event : curve->events ()) {
				auto const t = event->when.samples ();
				if (t <= 1500 || (t >= 7500 && t <= 10500) || t >= 14000) {
					assert (reference.count (t) && event->value == reference.at (t));
				}
			}
			for (auto const& p : reference) {
				auto const t = p.first;
				auto const start = t < 9000 ? 1500 : 10500;
				auto const end = t < 9000 ? 7500 : 14000;
				double const fraction = std::clamp (std::min (double (t - start) / a, double (end - t) / b), 0., 1.);
				double const expected = reset ? p.second * (1. - fraction) + fraction
				                              : p.second * std::pow (10., 3.5 * fraction / 20.);
				near (curve->eval (timepos_t (t)), expected);
			}
			session.undo (1);
			assert (*original == *std::unique_ptr<XMLNode> (&curve->get_state ()));
		}
	}
	assert (curve->set_interpolation (Evoral::ControlList::Discrete));
	GainBatch discrete ({{2000, 10000}}, rate, settings);
	discrete.collect_fader (other);
	assert (!discrete.size () && discrete.skipped);
	assert (curve->set_interpolation (Evoral::ControlList::Linear));
	curve->clear ();
	curve->fast_simple_add (timepos_t (2000), 0.5);
	curve->fast_simple_add (timepos_t (2000), 0.8);
	GainBatch duplicate ({{2000, 10000}}, rate, settings);
	duplicate.collect_fader (other);
	assert (!duplicate.size () && duplicate.skipped && curve->size () == 2);
	curve->clear ();
	curve->set_time_domain (BeatTime);
	auto tick = [] (int64_t n) { return timepos_t::from_ticks (n); };
	curve->fast_simple_add (tick (0), 0.2);
	curve->fast_simple_add (tick (400), 0.5);
	curve->fast_simple_add (tick (900), 0.8);
	auto const musical = std::unique_ptr<XMLNode> (&curve->get_state ());
	auto const lo = tick (100).samples () + 1;
	auto const hi = tick (700).samples () - 1;
	GainBatch beats ({{lo, hi}, {hi + 1000, hi + 1002}}, rate, settings);
	beats.collect_fader (other);
	assert (beats.skipped && beats.size () == 1);
	commit (session, beats);
	for (auto* p : curve->events ()) {
		assert (p->when.is_beats ());
		assert (p->when == tick (0) || p->when == tick (900) ||
		        (p->when.samples () >= lo && p->when.samples () <= hi));
	}
	near (curve->eval (tick (400)), 0.5 * factor);
	near (curve->eval (tick (800)), 0.74);
	session.undo (1);
	assert (*musical == *std::unique_ptr<XMLNode> (&curve->get_state ()));
	session.redo (1);
	assert (curve->time_domain () == BeatTime);
	near (curve->eval (tick (400)), 0.5 * factor);

	/* Leave a real region and manual fader change in a single persisted
	 * transaction. The synthetic source belongs to this test session. */
	auto source = SourceFactory::createWritable (DataType::AUDIO, session, dir + "/sample.wav", rate);
	auto file = std::dynamic_pointer_cast<SndFileSource> (source);
	std::vector<Sample> pcm (16000, 0.25f);
	assert (file && file->write (pcm.data (), pcm.size ()) == 16000);
	PBD::PropertyList props;
	props.add (Properties::name, std::string ("Line"));
	props.add (Properties::start, timepos_t (0));
	props.add (Properties::length, timecnt_t (16000));
	auto region = std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (source, props));
	track->playlist ()->add_region (region, timepos_t (1000));
	GainBatch lock ({{2000, 10000}}, rate, settings);
	region->set_position_locked (true);
	lock.collect (track->playlist ());
	assert (!lock.size () && lock.skipped);
	region->set_position_locked (false);
	region->set_video_locked (true);
	GainBatch video ({{2000, 10000}}, rate, settings);
	video.collect (track->playlist ());
	assert (!video.size () && video.skipped);
	region->set_video_locked (false);
	GainBatch unchanged ({{2000, 10000}}, rate, Dubbing::GainSettings {0., 5., 5., true});
	unchanged.collect (track->playlist ());
	assert (!unchanged.size () && !region->envelope_active ());
	GainBatch odd ({{2000, 2003}}, rate, true);
	odd.collect (track->playlist ());
	commit (session, odd);
	near (region->envelope ()->eval (timepos_t (1001)), std::pow (10., 0.05));
	near (region->envelope ()->eval (timepos_t (1002)), std::pow (10., 0.05));
	session.undo (1);
	GainBatch short_span ({{2000, 2030}}, rate, settings);
	short_span.collect (track->playlist ());
	commit (session, short_span);
	near (region->envelope ()->eval (timepos_t (1010)), factor);
	assert (region->envelope ()->size () == 5);
	session.undo (1);
	GainBatch last ({{2000, 10000}}, rate, settings);
	last.collect (track->playlist ());
	last.collect_fader (track);
	assert (last.size () == 2);
	commit (session, last);
	near (region->envelope ()->eval (timepos_t (1000 + a)), factor);
	near (region->envelope ()->eval (timepos_t (9000 - b)), factor);
	gain->automation_run (5000, 128);
	assert (!session.save_state (""));
}

static void
reopened (Session& session, std::string const& id)
{
	assert (!session.restore_history ("") && session.undo_depth () >= 1);
	auto track = std::dynamic_pointer_cast<AudioTrack> (session.route_by_id (PBD::ID (id)));
	assert (track && track->playlist ()->region_list ()->size () == 1);
	auto region = std::dynamic_pointer_cast<AudioRegion> (track->playlist ()->region_list ()->front ());
	auto gain = track->gain_control ();
	auto verify = [&] {
		assert (region->envelope_active () && gain->automation_state () == Play);
		double const factor = std::pow (10., -0.3);
		near (region->envelope ()->eval (timepos_t (4000)), factor);
		near (gain->alist ()->eval (timepos_t (5000)), 0.5 * factor);
	};
	verify ();
	gain->automation_run (5000, 128);
	session.undo (1);
	assert (!region->envelope_active () && gain->automation_state () == Off && gain->alist ()->empty ());
	near (gain->get_value (), 0.5);
	session.redo (1);
	verify ();
}

int main (int argc, char** argv)
{
	assert (argc == 3 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Gain test", ""));
		int const rate = std::stoi (argv[2]);
		Config->set_save_history (true);
		Config->set_history_depth (32);
		assert (!engine->set_sample_rate (rate) && !engine->start ());
		if (rate == 48000) {
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, std::string (argv[1]) + "/Gain", "Gain", &profile);
			exercise (session, argv[1]);
		}
		auto const dir = std::string (argv[1]) + "/Faders" + argv[2];
		std::string id;
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, dir, "Faders", &profile);
			exercise_faders (session, dir, id);
		}
		{
			Session session (*engine, dir, "Faders");
			reopened (session, id);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  libardour Dummy " << argv[2] << " Hz: envelopes, faders, transitions, time domains, reopened Undo/Redo\n";
}
