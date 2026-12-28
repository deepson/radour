/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <algorithm>
#include <cmath>
#include <iterator>
#include <map>
#include <memory>
#include <set>
#include <vector>

#include "pbd/stateful_diff_command.h"

#include "ardour/audio_track.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/dub_gain_undo.h"
#include "ardour/playlist.h"
#include "ardour/session.h"

namespace Dubbing {

struct GainSettings {
	double db         = 1.;
	double attack_ms  = 5.;
	double release_ms = 5.;
	bool   reset      = false; // unity in the interior, keep both transitions
};

/* Prepare edits off the live envelopes. The editor can ask about layers or
 * cancel without creating a transaction, enabling automation or dirtying audio. */
class GainBatch
{
public:
	using Sample = ARDOUR::samplepos_t;
	using Range  = std::pair<Sample, Sample>; // absolute, half open
	using Region = std::shared_ptr<ARDOUR::AudioRegion>;
	using List   = Evoral::ControlList;
	using Track  = std::shared_ptr<ARDOUR::AudioTrack>;
	using Curve  = std::shared_ptr<ARDOUR::AutomationList>;

	GainBatch (std::vector<Range> ranges, Sample rate, bool up)
		: GainBatch (std::move (ranges), rate, GainSettings {up ? 1. : -1.})
	{}

	GainBatch (std::vector<Range> ranges, Sample rate, GainSettings settings)
		: _settings (settings)
	{
		auto valid_ms = [] (double ms) { return std::isfinite (ms) && ms >= 0. && ms <= 5000.; };
		if (rate <= 0 || !valid_ms (settings.attack_ms) || !valid_ms (settings.release_ms) ||
		    !std::isfinite (settings.db) || std::abs (settings.db) > 60. || (!settings.reset && settings.db == 0.)) {
			return;
		}
		_attack  = std::max<Sample> (1, std::llround (rate * settings.attack_ms / 1000.));
		_release = std::max<Sample> (1, std::llround (rate * settings.release_ms / 1000.));
		std::sort (ranges.begin (), ranges.end ());
		for (auto const& range : ranges) {
			if (range.first < 0 || range.second <= range.first) {
				continue;
			}
			if (!_ranges.empty () && range.first <= _ranges.back ().second) {
				_ranges.back ().second = std::max (_ranges.back ().second, range.second);
			} else {
				_ranges.push_back (range);
			}
		}
		/* A one-sample span has no interior point between the two guards.
		 * Merge touching selections before dropping such isolated spans. */
		_ranges.erase (std::remove_if (_ranges.begin (), _ranges.end (),
		                               [] (Range const& r) { return r.second - r.first < 2; }), _ranges.end ());
	}

	// Same protected shoulders for a single region targeted by the GPUI host.
	// This only prepares the curve. The caller owns the undo transaction.
	std::unique_ptr<List> region_curve (Region const& r)
	{
		auto env = r->envelope ();
		if (locked (*r) || busy (env) || _ranges.empty ()) return nullptr;
		return prepare (env, _ranges.begin (), _ranges.end (), r->position_sample (),
		                r->length_samples (), 1., !r->envelope_active ());
	}

	std::unique_ptr<List> fader_curve (Track const& track)
	{
		collect_fader (track);
		if (_faders.size () != 1) return nullptr;
		return std::move (_faders.front ().after);
	}

	static bool editable_fader (Track const& track)
	{
		return track && track->gain_control () && available (track, track->gain_control ()->alist ());
	}

	void collect (std::shared_ptr<ARDOUR::Playlist> const& playlist)
	{
		if (!playlist || !_playlists.insert (playlist).second) {
			return;
		}
		std::vector<Range> covered;
		auto regions = playlist->region_list ();
		for (auto const& base : *regions) {
			auto region = std::dynamic_pointer_cast<ARDOUR::AudioRegion> (base);
			if (!region) {
				continue;
			}
			Sample const start  = region->first_sample ();
			Sample const length = region->length_samples ();
			if (length <= 0) {
				continue;
			}
			Sample const end = start + length;
			auto first = std::upper_bound (_ranges.begin (), _ranges.end (), start,
			                               [] (Sample x, Range const& r) { return x < r.second; });
			auto last = first;
			for (; last != _ranges.end () && last->first < end; ++last) {
				covered.emplace_back (std::max (start, last->first), std::min (end, last->second));
			}
			if (first == last) {
				continue;
			}
			if (locked (*region)) {
				++skipped;
				continue;
			}
			layers |= region->muted ();
			auto env = region->envelope ();
			if (env->time_domain () != Temporal::AudioTime || busy (env)) {
				++skipped;
				continue;
			}
			auto after = prepare (env, first, last, start, length, 1., !region->envelope_active ());
			if (after) {
				_edits.push_back ({region, playlist, start, length, region->envelope_active (),
				                   region->muted (), snapshot (env), std::move (after)});
			}
		}
		std::sort (covered.begin (), covered.end ());
		for (size_t i = 1; i < covered.size (); ++i) {
			if (covered[i].first < covered[i - 1].second) {
				layers = true;
				break;
			}
		}
	}

	/* Track automation is absolute and independent of playlist layers. A
	 * shared playlist still has a separate fader per selected track. */
	void collect_fader (Track const& track)
	{
		if (!track || !_tracks.insert (track).second) {
			return;
		}
		auto gain = track->gain_control ();
		auto env = gain ? gain->alist () : nullptr;
		if (!available (track, env)) {
			++skipped;
			return;
		}
		bool const manual = env->automation_state () == ARDOUR::Off;
		double const base = manual ? gain->get_save_value () : env->descriptor ().normal;
		auto after = prepare (env, _ranges.begin (), _ranges.end (), 0, 0, base, manual);
		if (after) {
			_faders.push_back ({track, env, manual, base, snapshot (env), std::move (after)});
		}
	}

	bool   has_ranges () const { return !_ranges.empty (); }
	size_t size () const { return _edits.size () + _faders.size (); }
	bool   layers  = false;
	bool   limited = false;
	size_t skipped = 0;

	/* Recheck after a modal confirmation. Other clients can still edit the
	 * session during its nested event loop. Never overwrite newer points. */
	bool current () const
	{
		for (auto const& e : _edits) {
			if (locked (*e.region) || busy (e.region->envelope ()) || e.region->muted () != e.muted ||
			    e.region->playlist () != e.playlist ||
			    e.region->first_sample () != e.start || e.region->length_samples () != e.length ||
			    e.region->envelope_active () != e.active) {
				return false;
			}
			if (*snapshot (e.region->envelope ()) != *e.before) {
				return false;
			}
		}
		for (auto const& e : _faders) {
			if (!available (e.track, e.env) || (e.manual && e.track->gain_control ()->get_save_value () != e.base) ||
			    *snapshot (e.env) != *e.before) {
				return false;
			}
		}
		return true;
	}

	/* Call once, inside the caller's single reversible command. */
	void apply (ARDOUR::Session& session)
	{
		for (auto const& p : _playlists) {
			p->freeze ();
		}
		for (auto& e : _edits) {
			auto envelope = e.region->envelope ();
			if (!e.active) {
				/* StatefulDiffCommand calls AudioRegion::post_set, which can
				 * truncate the envelope and interpolate its last point. Put the
				 * undo and redo snapshots on opposite sides of the flag change
				 * so both directions finish by restoring the exact curve. */
				session.add_command (envelope->memento_command (e.before.release (), nullptr));
				e.region->clear_changes ();
				e.region->set_envelope_active (true);
				session.add_command (new PBD::StatefulDiffCommand (e.region));
			}
			/* Keep the AutomationList's identity and interpolation. copy_events
			 * replaces its points under one write lock and emits StateChanged. */
			envelope->copy_events (*e.after);
			session.add_command (envelope->memento_command (e.before.release (), &envelope->get_state ()));
		}
		for (auto const& p : _playlists) {
			p->thaw ();
		}
		for (auto& e : _faders) {
			if (e.manual) {
				auto* value = new XMLNode ("ManualGain");
				value->set_property ("value", e.base);
				session.add_command (new MementoCommand<ARDOUR::GainControl> (new ARDOUR::DubGainUndo (*e.track), value, nullptr));
			}
			e.env->copy_events (*e.after);
			if (e.manual) {
				e.track->gain_control ()->set_automation_state (ARDOUR::Play);
			}
			session.add_command (e.env->memento_command (e.before.release (), &e.env->get_state ()));
		}
	}

private:
	struct Edit {
		Region                            region;
		std::shared_ptr<ARDOUR::Playlist> playlist;
		Sample                            start;
		Sample                            length;
		bool                              active;
		bool                              muted;
		std::unique_ptr<XMLNode>          before;
		std::unique_ptr<List>             after;
	};

	struct FaderEdit {
		Track                    track;
		Curve                    env;
		bool                     manual;
		double                   base;
		std::unique_ptr<XMLNode> before;
		std::unique_ptr<List>    after;
	};

	std::vector<Range>                          _ranges;
	std::vector<Edit>                           _edits;
	std::set<std::shared_ptr<ARDOUR::Playlist>> _playlists;
	std::vector<FaderEdit>                      _faders;
	std::set<Track>                             _tracks;
	GainSettings const                          _settings;
	Sample                                      _attack = 1;
	Sample                                      _release = 1;

	static std::unique_ptr<XMLNode> snapshot (Curve const& env)
	{
		return std::unique_ptr<XMLNode> (&env->get_state ());
	}

	static bool busy (Curve const& env)
	{
		auto const state = env->automation_state ();
		return env->frozen () || env->touching () || env->in_write_pass () || (state != ARDOUR::Off && state != ARDOUR::Play);
	}

	static bool available (Track const& track, Curve const& env)
	{
		auto gain = track->gain_control ();
		return gain && env && track->freeze_state () != ARDOUR::Track::Frozen && !gain->slaved () && !gain->touching () &&
		       !(gain->flags () & PBD::Controllable::NotAutomatable) && gain->alist () == env && !busy (env);
	}

	static bool locked (ARDOUR::AudioRegion const& r)
	{
		return r.locked () || r.position_locked () || r.video_locked ();
	}

	using Iterator = std::vector<Range>::const_iterator;
	using Position = Temporal::timepos_t;

	struct Window {
		Position start, peak, release, end;

		double weight (Position const& t) const
		{
			if (t <= start || t >= end) {
				return 0.;
			}
			if (t < peak) {
				return double (t.val () - start.val ()) / (peak.val () - start.val ());
			}
			if (t > release) {
				return double (end.val () - t.val ()) / (end.val () - release.val ());
			}
			return 1.;
		}
	};

	/* Compute both shoulders before clipping to a region. A cut inside
	 * a ramp must not restart it. For beat-based faders round the guards
	 * inward and reserve at least one tick for each transition. */
	bool window (Range const& r, Sample offset, bool beats, Window& w) const
	{
		Sample const span = r.second - r.first;
		Sample a = _attack, b = _release;
		if (a == b) {
			/* Preserve the original symmetric tool on odd-length ranges. */
			a = b = std::min (a, span / 2);
		} else if (a + b > span) {
			a = std::clamp<Sample> (std::llround (double (span) * a / (a + b)), 1, span - 1);
			b = span - a;
		}
		w = {Position (r.first - offset), Position (r.first + a - offset),
		     Position (r.second - b - offset), Position (r.second - offset)};
		if (beats) {
			auto lo = w.start.ticks ();
			auto hi = w.end.ticks ();
			if (Position::from_ticks (lo).samples () < r.first) {
				++lo;
			}
			if (Position::from_ticks (hi).samples () > r.second) {
				--hi;
			}
			if (hi - lo < 2 || Position::from_ticks (lo).samples () < r.first ||
			    Position::from_ticks (hi).samples () > r.second) {
				return false;
			}
			w = {Position::from_ticks (lo), Position::from_ticks (std::clamp (w.peak.ticks (), lo + 1, hi - 1)),
			     Position::from_ticks (std::clamp (w.release.ticks (), lo + 1, hi - 1)), Position::from_ticks (hi)};
		}
		return true;
	}

	/* length == 0 denotes an absolute track list. All other lists are
	 * region-local AudioTime, even when the editor selection uses beats. */
	std::unique_ptr<List> prepare (Curve const& env, Iterator first, Iterator last, Sample offset,
	                              Sample length, double base, bool inactive)
	{
		if (!std::isfinite (base) || base < env->descriptor ().lower || base > env->descriptor ().upper ||
		    (env->interpolation () != List::Linear && env->interpolation () != List::Exponential)) {
			++skipped;
			return nullptr;
		}
		/* Read a private copy. eval() on the playing list would share the
		 * mutable lookup cache with the audio thread. */
		List original (*env);
		std::map<Position, double> points;
		double const upper = env->descriptor ().upper;
		for (auto const* event : original.events ()) {
			if (event->when.time_domain () != env->time_domain () || !std::isfinite (event->value) ||
			    event->value < env->descriptor ().lower || event->value > upper ||
			    (inactive && event->value != base) || (!points.empty () && event->when <= points.rbegin ()->first)) {
				++skipped;
				return nullptr;
			}
			points.emplace_hint (points.end (), event->when, event->value);
		}

		/* A reloaded region can end at length - 1, a fresh one at length. */
		Position const terminal (!points.empty () && points.rbegin ()->first == Position (length)
		                         ? length : std::max<Sample> (0, length - 1));
		auto anchor = [&] (Position t) {
			if (length) {
				t = std::clamp (t, Position (0), terminal);
			}
			auto const right = points.lower_bound (t);
			if (right != points.end () && right->first == t) {
				return;
			}
			/* Exponential eval adds TINY_NUMBER between equal values.
			 * Keep flat segments bit exact, including silence. */
			double value = base;
			if (!points.empty ()) {
				if (right == points.begin ()) {
					value = right->second;
				} else {
					value = std::prev (right)->second;
					if (right != points.end () && value != right->second) {
						value = std::min (upper, original.eval (t));
					}
				}
			}
			points.emplace_hint (right, t, value);
		};
		std::vector<Window> windows;
		for (auto i = first; i != last; ++i) {
			Window w;
			if (!window (*i, offset, env->time_domain () == Temporal::BeatTime, w)) {
				++skipped;
				continue;
			}
			anchor (w.start);
			anchor (w.peak);
			anchor (w.release);
			anchor (w.end);
			windows.push_back (w);
		}

		bool changed = false;
		auto w = windows.begin ();
		for (auto& point : points) {
			Position const& t = point.first;
			while (w != windows.end () && t >= w->end) {
				++w;
			}
			if (w == windows.end ()) {
				break;
			}
			if (t <= w->start || (length && (t.is_negative () || t > terminal))) {
				continue;
			}
			double const weight = w->weight (t);
			double const value = _settings.reset ? point.second + (1. - point.second) * weight
			                                     : point.second * std::pow (10., _settings.db * weight / 20.);
			limited |= value > upper;
			double const adjusted = std::min (upper, value);
			changed |= point.second != adjusted;
			point.second = adjusted;
		}
		if (!changed) {
			return nullptr;
		}

		std::unique_ptr<List> after (new List (env->parameter (), env->descriptor (), *env));
		for (auto const& point : points) {
			after->fast_simple_add (point.first, point.second);
		}
		return after;
	}
};

} // namespace Dubbing
