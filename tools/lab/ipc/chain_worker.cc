// SPDX-License-Identifier: GPL-3.0-or-later
#include "chain_lane.h"

#include <csignal>
#include <cstdlib>
#include <ctime>
#include <sched.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <unistd.h>

namespace {
using namespace LabChains;
using namespace LabIPC;

bool render (Block& b, uint64_t, void* context) noexcept { return static_cast<Lane*> (context)->run (b); }

int
serve (Page& p, LADSPA_Descriptor const* d)
{
	Lane lanes[limit] {};
	for (unsigned i = 0; i < p.lanes; ++i) {
		if (!lanes[i].open (p, i, d)) {
			return 4;
		}
	}
	p.ready.store (p.lanes * p.stages, std::memory_order_release);
	unsigned idle = 0;
	uint64_t last = 0;
	while (!p.stop.load (std::memory_order_relaxed)) {
		// The coordinator samples process CPU only at batch boundaries.
		auto request = p.sample_request.load (std::memory_order_relaxed);
		if (request != last) {
			timespec t {};
			if (clock_gettime (CLOCK_PROCESS_CPUTIME_ID, &t)) {
				return 5;
			}
			p.cpu_ns.store (uint64_t (t.tv_sec) * 1000000000 + t.tv_nsec, std::memory_order_relaxed);
			p.sample_ack.store (request, std::memory_order_release);
			last = request;
		}
		bool work = false;
		for (unsigned i = 0; i < p.lanes; ++i) {
			work |= lanes[i].receiver->step (render, &lanes[i]);
		}
		if (work) {
			idle = 0;
		} else if (++idle == 4096) {
			idle = 0;
			sched_yield (); // outside the individual DSP calls
		}
	}
	return 0;
}
} // namespace

int
main (int argc, char** argv)
{
	using namespace LabChains;
	if (argc != 2 || prctl (PR_SET_PDEATHSIG, SIGKILL) || getppid () != std::strtol (argv[1], nullptr, 10) ||
	    prctl (PR_SET_DUMPABLE, 0) || prctl (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)) {
		return 1;
	}
	struct stat st {};
	if (fstat (shared_fd, &st) || st.st_size != sizeof (Page)) {
		return 1;
	}
	void* map = mmap (nullptr, sizeof (Page), PROT_READ | PROT_WRITE, MAP_SHARED, shared_fd, 0);
	close (shared_fd);
	if (map == MAP_FAILED) {
		return 1;
	}
	Page& p = *static_cast<Page*> (map);
	if (p.magic != signature || !p.lanes || p.lanes > limit || !p.stages ||
	    p.stages > limit || p.first_stage > limit - p.stages) {
		return 1;
	}
	Module plugin;
	int result = plugin.descriptor ? serve (p, plugin.descriptor) : 2;
	munmap (map, sizeof (Page));
	return result;
}
