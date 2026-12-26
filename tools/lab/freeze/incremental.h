// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <map>
#include <memory>
#include <string>
#include <vector>

#include "ardour/audio_track_freeze.h"

namespace ARDOUR {
class AudioRegion;
class PluginInsert;
}

namespace D5 {

using Inserts = std::vector<std::shared_ptr<ARDOUR::PluginInsert>>;
using Pcm = std::vector<ARDOUR::Sample>;
using Report = std::map<std::string, std::string>;

// Exactly one edit transaction on the private 500-clip fixture. No session
// pointer, DSP state or cache entry survives the owning worker.
struct Edit {
	unsigned checkpoint_blocks;
	std::vector<unsigned> regions; // one-based, in timeline order
	bool discard;
};

void apply_edit (ARDOUR::AudioTrack&, Edit const&);
Pcm experiment (ARDOUR::AudioTrack&, Inserts const&, ARDOUR::AudioTrackFreeze::Request const&, Edit const&, Report&);

} // namespace D5
