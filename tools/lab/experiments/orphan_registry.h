// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

// Test-only, synchronous observation on the control thread. Keep just IDs
// while resolving the source registry. References must not outlive the sample.
#include <fstream>
#include <memory>
#include <stdexcept>
#include <string>
#include <vector>
#include <nlohmann/json.hpp>

#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audiofilesource.h"
#include "ardour/automation_control.h"
#include "ardour/playlist.h"
#include "ardour/session.h"
#include "ardour/session_playlists.h"

namespace Orphans {

inline void observe (ARDOUR::Session& s, std::string const& path)
{
	using namespace ARDOUR;
	using Json = nlohmann::json;
	Json out {{"used", Json::object ()}, {"unused", Json::object ()},
	          {"sources", Json::object ()}, {"tracks", Json::object ()}};
	for (bool used : {true, false}) {
		for (auto const& p : used ? s.playlists ()->get_used () : s.playlists ()->get_unused ()) {
			out[used ? "used" : "unused"][p->id ().to_s ()] = {{"name", p->name ()}, {"regions", p->n_regions ()}};
		}
	}
	std::vector<PBD::ID> ids;
	s.foreach_source ([&] (std::shared_ptr<Source> src) { ids.push_back (src->id ()); });
	for (auto const& id : ids) {
		auto src = std::dynamic_pointer_cast<AudioFileSource> (s.source_by_id (id));
		if (src) {
			out["sources"][id.to_s ()] = {{"path", src->path ()}, {"empty", src->empty ()}};
		}
	}
	auto tracks = s.get_tracks ();
	for (auto const& route : *tracks) {
		auto track = std::dynamic_pointer_cast<AudioTrack> (route);
		if (!track) continue;
		auto src = track->write_source (0);
		out["tracks"][track->id ().to_s ()] = {
		    {"name", track->name ()}, {"playlist", track->playlist ()->id ().to_s ()},
		    {"armed", track->rec_enable_control ()->get_value () != 0},
		    {"writer", src ? src->id ().to_s () : ""}};
	}
	std::ofstream file;
	file.exceptions (std::ios::badbit | std::ios::failbit);
	file.open (path);
	file << out << '\n';
	file.close ();
}

} // namespace Orphans
