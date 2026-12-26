// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <string>

#include "protocol.h"

namespace Bridge {

// Also exposed through the LV2 status port.
enum class Status { Starting, Running, Disconnected, Timeout, BadReply, StartFailed };

// Owned exclusively by the service thread. No process management or pipe
// operations are reachable from the live audio callback.
class Process {
public:
	Process (const std::string& bundle, uint32_t rate, unsigned nodes = 1);
	~Process ();
	Process (const Process&) = delete;
	Process& operator= (const Process&) = delete;

	Status start ();
	// gains points to one control stream per node, in processing order.
	Status run (uint64_t sequence, const Audio& samples, const Audio* gains, Audio& output);
	bool exited (int wait_ms);
	void stop ();

private:
	bool reap ();
	std::string executable;
	std::string parent;
	const uint32_t rate;
	const unsigned nodes;
	int pid = -1;
	int pidfd = -1;
	int send_fd = -1;
	int receive_fd = -1;
};

} // namespace Bridge
