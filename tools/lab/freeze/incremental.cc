// SPDX-License-Identifier: GPL-3.0-or-later
#include "incremental.h"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <optional>
#include <stdexcept>
#include <glibmm/checksum.h>

#include "ardour/amp.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioplaylist.h"
#include "ardour/audioregion.h"
#include "ardour/midi_state_tracker.h"
#include "ardour/plugin_insert.h"
#include "ardour/process_thread.h"
#include "ardour/session.h"

namespace D5 {
namespace {
using namespace ARDOUR;
using namespace Temporal;
using namespace std;
using Freeze = AudioTrackFreeze;
using Request = Freeze::Request;
using Action = Freeze::Action;
using Status = Freeze::Status;
using Clips = vector<shared_ptr<AudioRegion>>;

void
require (bool ok, char const* reason)
{
	if (!ok) {
		throw runtime_error (reason);
	}
}

Clips
timeline (AudioTrack& track, Edit const& edit)
{
	auto regions = track.playlist ()->region_list ();
	require (regions && regions->size () == 500 && !edit.regions.empty (), "Expected a synthetic edit");
	Clips clips;
	for (auto const& region : *regions) {
		auto clip = dynamic_pointer_cast<AudioRegion> (region);
		require (clip && !clip->muted () && !clip->has_region_fx (), "Unexpected region state");
		clips.push_back (clip);
	}
	sort (clips.begin (), clips.end (), [] (auto const& a, auto const& b) { return a->first_sample () < b->first_sample (); });
	unsigned previous = 0;
	for (auto number : edit.regions) {
		require (number > previous && number <= clips.size (), "Expected unique, increasing region numbers");
		previous = number;
	}
	return clips;
}

string
digest (Pcm const& pcm)
{
	Glib::Checksum hash (Glib::Checksum::CHECKSUM_SHA256);
	hash.update (reinterpret_cast<guchar const*> (pcm.data ()), pcm.size () * sizeof (Sample));
	return hash.get_string ();
}

Pcm
interleave (Freeze::Audio const& audio)
{
	require (audio.size () == 2 && audio[0].size () == audio[1].size (), "Invalid freeze output");
	Pcm pcm (audio[0].size () * 2);
	for (size_t i = 0; i < audio[0].size (); ++i) {
		pcm[2 * i]     = audio[0][i];
		pcm[2 * i + 1] = audio[1][i];
	}
	return pcm;
}

// The request, graph, binaries, trim and mapping are sealed by construction
// for this single worker. Re-read the effective playlist and the static ACE
// controls on each lookup. No serialized continuation or cross-job key.
struct Inputs {
	Pcm dry;
	Pcm controls;

	Inputs (AudioTrack& track, Inserts const& inserts, Request const& req)
	{
		auto playlist = dynamic_pointer_cast<AudioPlaylist> (track.playlist ());
		require (playlist && !track.session ().engine ().session (), "Detached playlist required");
		for (size_t j = 0; j < req.prefix.size (); ++j) {
			auto const& insert = inserts.at (j);
			require (insert->id () == req.prefix[j] && insert->active () && insert->enabled () &&
			         !insert->has_sidechain () && !insert->effective_latency (), "Changed insert");
			for (uint32_t lane = 0; lane < insert->get_count (); ++lane) {
				auto plugin = insert->plugin (lane);
				for (uint32_t port = 0; port < plugin->parameter_count (); ++port) {
					if (plugin->parameter_is_input (port) && plugin->parameter_is_control (port)) {
						auto control = insert->automation_control (Evoral::Parameter (PluginAutomation, 0, port));
						require (control && control->automation_state () == Off, "Static parameters only");
						controls.push_back (plugin->get_parameter (port));
					}
				}
			}
		}

		auto const end = req.end + req.tail;
		dry.resize (2 * end);
		Pcm data (req.block), mix (req.block), gain (req.block);
		for (samplepos_t pos = 0; pos < end; pos += req.block) {
			auto const n = min<samplecnt_t> (req.block, end - pos);
			for (unsigned c = 0; c < 2; ++c) {
				auto count = playlist->read (data.data (), mix.data (), gain.data (), timepos_t (pos), timecnt_t (n), c);
				require (count == n, "Incomplete playlist read");
				for (samplecnt_t i = 0; i < n; ++i) {
					dry[2 * (pos + i) + c] = data[i];
				}
			}
		}
	}

	bool matches (Inputs const& other, size_t frames) const
	{
		return dry.size () == other.dry.size () && frames <= dry.size () / 2 &&
		       controls.size () == other.controls.size () && !controls.empty () &&
		       !memcmp (controls.data (), other.controls.data (), controls.size () * sizeof (Sample)) &&
		       !memcmp (dry.data (), other.dry.data (), 2 * frames * sizeof (Sample));
	}
};

// The actual route processors, tracker and buffers remain alive at the
// exact block boundary. This object cannot seek, clone or rewind them.
class Continuation {
public:
	Continuation (AudioTrack& track, shared_ptr<PluginInsert> const& last, Request const& req)
	    : _track (track), _last (last), _block (req.block), _end (req.end + req.tail)
	{
		_buffers.ensure_buffers (track.n_channels (), _block);
		_buffers.set_count (track.n_channels ());
		for (int i = 0; i < 32; ++i) {
			_buffers.silence (_block, 0);
			track.trim ()->run (_buffers, 0, _block, 1., _block, true);
		}
	}
	Continuation (Continuation const&) = delete;
	Continuation& operator= (Continuation const&) = delete;

	uint64_t advance (samplepos_t until, Pcm& pcm)
	{
		require (_pos < until && until <= _end && (until == _end || until % _block == 0) &&
		         pcm.size () == size_t (2 * _end), "Unsafe resume point");
		uint64_t blocks = 0;
		while (_pos < until) {
			auto n = min<samplecnt_t> (_block, until - _pos);
			require (!_track.export_stuff (_buffers, _pos, n, _last, true, false, true, _tracker), "Native continuation failed");
			for (unsigned c = 0; c < 2; ++c) {
				auto data = _buffers.get_audio (c).data ();
				for (samplecnt_t i = 0; i < n; ++i) {
					require (isfinite (data[i]), "Non-finite continuation");
					pcm[2 * (_pos + i) + c] = data[i];
				}
			}
			_pos += n;
			++blocks;
		}
		return blocks;
	}

private:
	AudioTrack& _track;
	shared_ptr<PluginInsert> _last;
	pframes_t _block;
	samplepos_t _end;
	samplepos_t _pos = 0;
	BufferSet _buffers;
	MidiNoteTracker _tracker;
};

// The CLI cannot import an assembled result back into AudioTrackFreeze.
// This second, process-local slot belongs to a single fixed graph and span.
class Slot {
public:
	Slot (Inputs const& inputs, Pcm pcm)
	    : _inputs (inputs), _pcm (std::move (pcm)), _sum (digest (_pcm)) {}

	Pcm const* read (Inputs const& now) const
	{
		return _inputs.matches (now, _pcm.size () / 2) && _sum == digest (_pcm) ? &_pcm : nullptr;
	}

private:
	Inputs _inputs;
	Pcm _pcm;
	string _sum;
};

void
measure (Clips const& clips, Edit const& edit, Inputs const& before, Inputs const& after,
         Pcm const& original, Pcm const& changed, Report& stats)
{
	auto const first = clips.at (edit.regions.front () - 1)->first_sample ();
	auto const end = samplepos_t (original.size () / 2);
	require (original.size () == changed.size () && changed.size () == after.dry.size (), "Length mismatch");
	vector<bool> edited (end), speech (end);
	for (size_t i = 0; i < clips.size (); ++i) {
		auto const pos = clips[i]->first_sample ();
		auto const until = pos + clips[i]->length_samples ();
		require (pos >= 0 && until <= end, "Invalid clip extent");
		fill (speech.begin () + pos, speech.begin () + until, true);
		if (binary_search (edit.regions.begin (), edit.regions.end (), i + 1)) {
			fill (edited.begin () + pos, edited.begin () + until, true);
		}
	}
	auto const last = clips.back ()->first_sample () + clips.back ()->length_samples ();
	uint64_t dry_differences = 0, later = 0, pauses = 0, tail = 0, wet_gaps = 0;
	for (samplepos_t i = 0; i < end; ++i) {
		if (memcmp (&before.dry[2 * i], &after.dry[2 * i], 2 * sizeof (Sample))) {
			require (edited[i], "Edit leaked into another input region");
			++dry_differences;
		}
		if (!speech[i] && i < last && (changed[2 * i] != 0 || changed[2 * i + 1] != 0)) {
			++wet_gaps;
		}
		if (memcmp (&original[2 * i], &changed[2 * i], 2 * sizeof (Sample))) {
			require (i >= first, "Output changed before the first edit");
			if (!edited[i]) {
				if (i >= last) {
					++tail;
				} else if (speech[i]) {
					++later;
				} else {
					++pauses;
				}
			}
		}
	}
	require (dry_differences > 0, "Edit did not change the input");
	stats["first_edit_frame"]       = to_string (first);
	stats["dry_changed_frames"]     = to_string (dry_differences);
	stats["later_region_changes"]   = to_string (later);
	stats["gap_changes"]            = to_string (pauses);
	stats["tail_changes"]           = to_string (tail);
	stats["nonzero_gap_frames"]     = to_string (wet_gaps);
	stats["clip_only_wrong_frames"] = to_string (later + pauses + tail);
}
} // namespace

void
apply_edit (ARDOUR::AudioTrack& track, Edit const& edit)
{
	auto clips = timeline (track, edit);
	for (auto number : edit.regions) {
		auto const& region = clips.at (number - 1);
		region->set_scale_amplitude (region->scale_amplitude () * .5f);
	}
}

Pcm
experiment (ARDOUR::AudioTrack& track, Inserts const& inserts, ARDOUR::AudioTrackFreeze::Request const& req,
            Edit const& edit, Report& stats)
{
	auto const end = req.end + req.tail;
	auto const cut = samplepos_t (edit.checkpoint_blocks) * req.block;
	require (req.start == 0 && req.block == 256 && cut > 0 && cut < req.end &&
	         req.prefix.size () >= 2 && req.prefix.size () <= inserts.size (), "Invalid experiment bounds");
	auto clips = timeline (track, edit);
	Freeze core (track);
	auto cold = core.render (req, Action::Freeze);
	require (cold.status == Status::Frozen && cold.audio, "Initial freeze failed");
	auto hit = core.render (req, Action::ReadFrozen);
	require (hit.status == Status::Hit && !hit.dsp_calls && hit.audio == cold.audio, "Initial hit failed");
	auto original = interleave (*hit.audio);
	stats["cold_calls"] = to_string (cold.dsp_calls);
	stats["initial_hit_calls"] = to_string (hit.dsp_calls);
	stats["old_key"] = hit.key;
	Inputs const before (track, inserts, req);

	auto cursor = make_unique<Continuation> (track, inserts.at (req.prefix.size () - 1), req);
	Pcm candidate (original.size ());
	auto const prepared = cursor->advance (cut, candidate);
	require (!memcmp (candidate.data (), original.data (), 2 * cut * sizeof (Sample)), "Checkpoint disagrees with D5");
	stats["preparation_blocks"] = to_string (prepared);
	if (edit.discard) {
		cursor.reset ();
	}

	apply_edit (track, edit);
	auto stale = core.render (req, Action::ReadFrozen);
	require (stale.status == Status::Stale && !stale.audio && !stale.dsp_calls && stale.key != hit.key, "Old freeze accepted");
	stats["new_key"] = stale.key;
	auto const total = (end + req.block - 1) / req.block;
	auto const first = clips.at (edit.regions.front () - 1)->first_sample ();
	optional<Slot> result;
	uint64_t work = 0;
	uint64_t hits = 0;
	auto render = [&] () -> Pcm const& {
		Inputs const now (track, inserts, req);
		if (result) {
			if (auto cached = result->read (now)) {
				++hits;
				return *cached;
			}
		}

		Pcm assembled (original.size ());
		if (cursor && first >= cut && before.matches (now, cut)) {
			// Only the verified past is reusable. Every later region, pause
			// and tail sample depends on the state at the edit.
			copy_n (original.begin (), 2 * cut, assembled.begin ());
			work += cursor->advance (end, assembled);
			stats["decision"] = "resume";
		} else {
			// Never move a stateful effect directly to the edited clip.
			cursor.reset ();
			auto fresh = core.render (req, Action::Render);
			require (fresh.status == Status::Rendered && fresh.audio && fresh.key == stale.key, "Full fallback failed");
			assembled = interleave (*fresh.audio);
			work += total;
			stats["fallback_calls"] = to_string (fresh.dsp_calls);
			stats["decision"] = edit.discard ? "full-lost-state" : "full-changed-history";
		}
		cursor.reset ();
		result.emplace (now, std::move (assembled));
		auto pcm = result->read (now);
		require (pcm, "Invalid local entry");
		return *pcm;
	};

	auto const first_digest = digest (render ());
	auto const recomputed = work;
	require (result && !result->read (before), "Edited result accepted the old input");
	auto const& repeat = render ();
	require (hits == 1 && work == recomputed && digest (repeat) == first_digest, "Failed repeated render");
	stats["recomputed_blocks"] = to_string (recomputed);
	stats["reused_blocks"] = to_string (total - recomputed);
	stats["total_blocks"] = to_string (total);
	stats["reused_frames"] = to_string ((total - recomputed) * req.block);
	stats["repeat_blocks"] = to_string (work - recomputed);
	stats["repeat_hits"] = to_string (hits);
	stats["first_pcm"] = first_digest;
	measure (clips, edit, before, Inputs (track, inserts, req), original, repeat, stats);
	return repeat;
}
} // namespace D5
