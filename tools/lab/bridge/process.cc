// SPDX-License-Identifier: GPL-3.0-or-later
#include "process.h"

#include <cerrno>
#include <chrono>
#include <cmath>
#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
// Some glibc releases omit the C++ linkage guards in this header.
extern "C" {
#include <sys/pidfd.h>
}
#include <sys/wait.h>
#include <thread>
#include <unistd.h>
#include <utility>

namespace Bridge {

using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

namespace {

struct Pipe {
	int ends[2] {-1, -1};
	~Pipe ()
	{
		for (int fd : ends) {
			if (fd >= 0) {
				close (fd);
			}
		}
	}
};

// Both directions share one deadline, including short reads and EINTR.
template<typename Packet>
Status
transfer (int fd, Packet& packet, short event, Clock::time_point deadline, size_t left = sizeof (Packet))
{
	if (left > sizeof packet) {
		return Status::BadReply;
	}
	pollfd p {fd, event, 0};
	char* pos = reinterpret_cast<char*> (&packet);
	while (left) {
		const auto ms = std::chrono::ceil<std::chrono::milliseconds> (deadline - Clock::now ());
		if (ms.count () <= 0) {
			return Status::Timeout;
		}
		const int ready = poll (&p, 1, ms.count ());
		if (!ready || (ready < 0 && errno == EINTR)) {
			continue;
		}
		if (ready < 0 || !(p.revents & event)) {
			return Status::Disconnected;
		}
		const ssize_t n = event == POLLIN ? read (fd, pos, left) : write (fd, pos, left);
		if (n < 0 && (errno == EAGAIN || errno == EINTR)) {
			continue;
		}
		if (n <= 0) {
			return Status::Disconnected;
		}
		pos += n;
		left -= n;
	}
	return Status::Running;
}

} // namespace

Process::Process (const std::string& bundle, uint32_t rate, unsigned nodes)
	: executable (bundle + "bridge-host")
	, parent (std::to_string (getpid ()))
	, rate (rate)
	, nodes (nodes)
{
}

Process::~Process ()
{
	stop ();
	if (pidfd >= 0) {
		close (pidfd);
	}
}

Status
Process::start ()
{
	if (nodes == 0 || nodes > max_nodes || !reap ()) {
		return Status::StartFailed;
	}
	Pipe to, from;
	if (pipe2 (to.ends, O_CLOEXEC) || pipe2 (from.ends, O_CLOEXEC) ||
	    fcntl (to.ends[1], F_SETFL, O_NONBLOCK) || fcntl (from.ends[0], F_SETFL, O_NONBLOCK)) {
		return Status::StartFailed;
	}
	posix_spawn_file_actions_t actions;
	if (posix_spawn_file_actions_init (&actions)) {
		return Status::StartFailed;
	}
	char* argv[] = {executable.data (), parent.data (), nullptr};
#ifdef BRIDGE_SANITIZE
	char options[] = "ASAN_OPTIONS=detect_leaks=0";
	char* env[] = {options, nullptr};
#else
	char* env[] = {nullptr};
#endif
	const bool failed =
	    posix_spawn_file_actions_adddup2 (&actions, to.ends[0], STDIN_FILENO) ||
	    posix_spawn_file_actions_adddup2 (&actions, from.ends[1], STDOUT_FILENO) ||
#ifndef BRIDGE_SANITIZE
	    posix_spawn_file_actions_addopen (&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0) ||
#endif
	    posix_spawn_file_actions_addchdir_np (&actions, "/") ||
	    posix_spawn_file_actions_addclosefrom_np (&actions, 3) ||
	    posix_spawn (&pid, executable.c_str (), &actions, nullptr, argv, env);
	posix_spawn_file_actions_destroy (&actions);
	if (failed) {
		pid = -1;
		return Status::StartFailed;
	}
	// Release the child's ends before the handshake so a failed load sends EOF.
	close (std::exchange (to.ends[0], -1));
	close (std::exchange (from.ends[1], -1));
	send_fd = std::exchange (to.ends[1], -1);
	receive_fd = std::exchange (from.ends[0], -1);
	pidfd = pidfd_open (pid, 0);
	if (pidfd < 0) {
		return Status::StartFailed;
	}
	Audio unused;
	return run (0, {}, nullptr, unused);
}

Status
Process::run (uint64_t sequence, const Audio& samples, const Audio* gains, Audio& output)
{
	if (send_fd < 0 || (sequence && !gains)) {
		return Status::Disconnected;
	}
	Request req;
	const size_t bytes = request_size (sequence ? nodes : 1);
	if (!sequence) {
		std::memset (&req, 0, bytes);
	} else {
		for (unsigned i = 0; i < frames; ++i) {
			req.samples[i] = encode (samples[i]);
		}
		for (unsigned n = 0; n < nodes; ++n) {
			for (unsigned i = 0; i < frames; ++i) {
				req.gain[n][i] = encode (gains[n][i]);
			}
		}
	}
	req.id = header (request_tag (nodes), rate, sequence);
	Reply reply;
	const auto deadline = Clock::now () + (sequence ? 200ms : 1000ms);
	Status status = transfer (send_fd, req, POLLOUT, deadline, bytes);
	if (status == Status::Running) {
		status = transfer (receive_fd, reply, POLLIN, deadline);
	}
	if (status != Status::Running) {
		return status;
	}
	if (reply.id != header (reply_tag (nodes), rate, sequence)) {
		return Status::BadReply;
	}
	for (unsigned i = 0; i < frames; ++i) {
		output[i] = decode (reply.samples[i]);
		if (!std::isfinite (output[i])) {
			return Status::BadReply;
		}
	}
	return Status::Running;
}

bool
Process::exited (int wait_ms)
{
	pollfd p {pidfd, POLLIN, 0};
	return poll (&p, 1, wait_ms) > 0;
}

bool
Process::reap ()
{
	if (pid < 0) {
		return true;
	}
	const int rc = waitpid (pid, nullptr, WNOHANG);
	if (rc != pid && !(rc == -1 && errno == ECHILD)) {
		return false;
	}
	if (pidfd >= 0) {
		close (pidfd);
	}
	pid = pidfd = -1;
	return true;
}

void
Process::stop ()
{
	if (send_fd >= 0) {
		close (send_fd);
		close (receive_fd);
		send_fd = receive_fd = -1;
	}
	if (reap ()) {
		return;
	}
	if (pidfd >= 0) {
		// Give LADSPA cleanup a chance on normal EOF. Signal via the handle
		// even if another thread in the DAW already reaped the child.
		if (!exited (40)) {
			pidfd_send_signal (pidfd, SIGKILL, nullptr, 0);
		}
	} else if (waitpid (pid, nullptr, WNOHANG) == 0) {
		// Failure to acquire a handle, e.g. due to a descriptor limit.
		kill (pid, SIGKILL);
	}
	// No unbounded wait in cleanup, even for an uninterruptible process.
	// Retain ownership on timeout and refuse to start a second child.
	const auto deadline = Clock::now () + 250ms;
	while (!reap () && Clock::now () < deadline) {
		std::this_thread::sleep_for (1ms);
	}
}

} // namespace Bridge
