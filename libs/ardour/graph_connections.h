/* SPDX-License-Identifier: GPL-2.0-or-later */
#pragma once

#include <unordered_map>
#include <vector>
#include "ardour/port_engine.h"

namespace ARDOUR {

/* Limit each JACK connection lookup to the current edge discovery pass.
 * No sharing across threads, nested sorts or graph-order notifications.
 * Keep using Route::direct_feeds_according_to_reality for sends, sidechains,
 * inserts, MIDI, surround routing and feedback detection. */
class GraphConnections {
public:
	GraphConnections ();
	~GraphConnections () { current = previous; }
	GraphConnections (GraphConnections const&) = delete;
	GraphConnections& operator= (GraphConnections const&) = delete;

	static bool connected (PortEngine&, PortEngine::PortHandle, std::string const&);

private:
	using Ports = std::unordered_map<PortEngine::PortPtr, std::vector<std::string>>;
	Ports ports;
	GraphConnections* previous;
	static thread_local GraphConnections* current;
};

} // namespace ARDOUR
