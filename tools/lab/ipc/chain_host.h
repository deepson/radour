// SPDX-License-Identifier: GPL-3.0-or-later
// Offline coordinator only. Never call process supervision from an audio callback.
#pragma once
#include "chain_page.h"

#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <filesystem>
#include <memory>
#include <sched.h>
#include <spawn.h>
#include <string>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

namespace LabChains {
using LabIPC::Client;
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit (1); } } while (0)

struct Layout {
	char const* name;
	unsigned lanes, depth, hosts;
	bool serial () const { return lanes == 1 && hosts > 1; }
};

struct Host {
	pid_t pid = -1;
	int status = 0;
	uint64_t incarnation = 0;
	Page* page = nullptr;
	std::unique_ptr<Client> client[limit];

	bool exited ()
	{
		if (pid == -1) {
			return true;
		}
		auto result = waitpid (pid, &status, WNOHANG);
		CHECK (result >= 0 || errno == EINTR);
		if (result == pid) {
			pid = -1;
			return true;
		}
		return false;
	}

	bool wait_exit (Clock::duration allowance)
	{
		auto until = Clock::now () + allowance;
		while (!exited ()) {
			if (Clock::now () >= until) {
				return false;
			}
			usleep (200);
		}
		return true;
	}

	void start (Layout config, unsigned index)
	{
		CHECK (pid == -1 && !page);
		int fd = memfd_create ("lab-ipc-chain", MFD_CLOEXEC | MFD_ALLOW_SEALING);
		CHECK (fd >= 0 && !ftruncate (fd, sizeof (Page)));
		CHECK (!fcntl (fd, F_ADD_SEALS, F_SEAL_GROW | F_SEAL_SHRINK | F_SEAL_SEAL));
		void* ptr = mmap (nullptr, sizeof (Page), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
		CHECK (ptr != MAP_FAILED);
		std::memset (ptr, 0, sizeof (Page));
		page = new (ptr) Page;
		page->lanes = config.hosts == 1 ? config.lanes : 1;
		page->stages = config.serial () ? 1 : config.depth;
		page->first_stage = config.serial () ? index : 0;
		++incarnation;
		for (unsigned i = 0; i < page->lanes; ++i) {
			page->rings[i].generation.store (incarnation);
			client[i] = std::make_unique<Client> (page->rings[i]);
		}

		// Pass precisely this mapping through exec. Never inherit sibling rings.
		std::string path = (std::filesystem::read_symlink ("/proc/self/exe").parent_path () / "chain_worker").string ();
		std::string parent = std::to_string (getpid ());
		char* args[] = {path.data (), parent.data (), nullptr};
		char* env[] = {nullptr};
		posix_spawn_file_actions_t actions;
		CHECK (!posix_spawn_file_actions_init (&actions));
		CHECK (!posix_spawn_file_actions_adddup2 (&actions, fd, shared_fd));
		CHECK (!posix_spawn_file_actions_addclosefrom_np (&actions, shared_fd + 1));
		CHECK (!posix_spawn (&pid, path.c_str (), &actions, nullptr, args, env));
		posix_spawn_file_actions_destroy (&actions);
		close (fd);
		auto until = Clock::now () + 3s;
		while (!page->ready.load (std::memory_order_acquire)) {
			CHECK (!exited () && Clock::now () < until);
			usleep (100);
		}
		CHECK (page->ready.load () == page->lanes * page->stages);
		CHECK (pid > 0 && pid != getpid ());
	}

	// Only this supervisor reaps its own children. No signal after waitpid.
	void stop (int expected_signal = 0)
	{
		CHECK (page);
		page->stop.store (1);
		if (!wait_exit (100ms)) {
			CHECK (pid > 0 && !kill (pid, SIGKILL));
			CHECK (wait_exit (2s));
		}
		if (expected_signal) {
			CHECK (WIFSIGNALED (status) && WTERMSIG (status) == expected_signal);
		} else {
			CHECK (WIFEXITED (status) && !WEXITSTATUS (status));
			CHECK (page->cleaned.load () == page->ready.load ());
		}
		for (auto& c : client) {
			c.reset ();
		}
		page->~Page ();
		CHECK (!munmap (page, sizeof (Page)));
		page = nullptr;
	}

	void wait_stopped ()
	{
		auto until = Clock::now () + 2s;
		for (;;) {
			int result;
			auto rc = waitpid (pid, &result, WNOHANG | WUNTRACED);
			if (rc == pid) {
				CHECK (WIFSTOPPED (result) && WSTOPSIG (result) == SIGSTOP);
				return;
			}
			CHECK (!rc && Clock::now () < until);
			usleep (100);
		}
	}

	void await_reply (Client& c)
	{
		// Outside the ring and DSP calls. A dead worker leaves the uncommitted
		// slot owned by the dead incarnation, so pop must fall back to dry.
		auto until = Clock::now () + 2s;
		for (unsigned spin = 0; !c.ready (); ++spin) {
			if ((spin & 4095) == 4095) {
				if (exited ()) {
					return;
				}
				CHECK (Clock::now () < until);
				sched_yield ();
			}
		}
	}
};

} // namespace LabChains
