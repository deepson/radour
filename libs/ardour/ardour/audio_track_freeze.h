// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <functional>
#include <memory>
#include <string>
#include <vector>

#include "pbd/id.h"
#include "ardour/libardour_visibility.h"
#include "ardour/types.h"

namespace ARDOUR {

class AudioTrack;

/** One offline prefix, owned by the caller for less than the track's lifetime.
 * Use only on the owner thread of an isolated session detached from the engine,
 * without concurrent edits. No session objects or plugin state are replaced.
 */
class LIBARDOUR_API AudioTrackFreeze
{
public:
	struct Request {
		std::vector<PBD::ID> prefix; // all insert IDs, in order, from the first
		samplepos_t start = 0; // return [start, end + tail), warm up from zero
		samplepos_t end   = 0; // exclusive, must cover the last region
		samplecnt_t tail  = -1; // explicit cutoff, including for feedback effects
		pframes_t   block = 0;
	};

	enum class Action {
		Render,    // always use fresh DSP, leave the cache alone
		Freeze,    // explicitly replace the entry after two identical renders
		ReadFrozen // validate before use, no implicit rerender on a miss
	};
	enum class Status {
		Rendered, Frozen, Hit, Empty, Stale, Cancelled, Refused, Failed
	};

	using Audio = std::vector<std::vector<Sample>>; // planar, session sample rate
	struct Result {
		Status status = Status::Failed;
		std::string reason;
		std::string key;
		uint64_t dsp_calls = 0;
		std::shared_ptr<Audio const> audio; // null on every failure
	};

	explicit AudioTrackFreeze (AudioTrack& track) : _track (track) {}
	AudioTrackFreeze (AudioTrackFreeze const&) = delete;
	AudioTrackFreeze& operator= (AudioTrackFreeze const&) = delete;

	/** The cancellation predicate receives the DSP call count between blocks.
	 * It may call unfreeze(), but must not re-enter render, edit the session
	 * or pump the UI event loop. */
	using Cancel = std::function<bool (uint64_t)>;
	Result render (Request const&, Action, Cancel cancelled = {});
	void unfreeze ();

private:
	AudioTrack& _track;
	std::shared_ptr<Audio const> _audio;
	std::string _key;
	std::string _checksum;
	uint64_t _generation = 0;
};

} // namespace ARDOUR
