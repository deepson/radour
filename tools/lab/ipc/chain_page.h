// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "ring.h"

namespace LabChains {
constexpr unsigned limit = 4;
constexpr int shared_fd = 3;
constexpr uint64_t signature = 0x4c41424950430001ULL;

// One sealed-size memfd per process lifetime, one SPSC pair per resident chain.
// Configuration is immutable after spawn. Only the test supervisor injects faults.
struct Page {
	uint64_t magic = signature;
	unsigned lanes, first_stage, stages;
	alignas (LabIPC::alignment) std::atomic<uint64_t> stop {0}, fault {0}, sample_request {0};
	alignas (LabIPC::alignment) std::atomic<uint64_t> ready {0}, cleaned {0}, cpu_ns {0}, sample_ack {0};
	LabIPC::Shared rings[limit];
};

inline uint64_t
address (unsigned lane, unsigned stage)
{
	return 1 + limit * lane + stage;
}
} // namespace LabChains
