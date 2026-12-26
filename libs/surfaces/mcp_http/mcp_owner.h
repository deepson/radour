/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <exception>
#include <functional>
#include <memory>
#include <mutex>
#include <stdexcept>

#include "pbd/base_ui.h"

namespace ArdourSurface {

/* Unlike an unbounded wait for call_slot(), this can be cancelled if the
 * UI stops servicing requests while joining the HTTP thread. The mutex
 * protects both the start of the operation and its borrowed references.
 * Never dispatch through g_main_context_invoke: it can run on the caller. */
inline void
on_owner (BaseUI& ui, const std::atomic<bool>& running, std::function<void ()> fn)
{
	if (!running) {
		throw std::runtime_error ("MCP is stopping");
	}
	struct Job {
		std::mutex mutex;
		std::condition_variable signal;
		std::function<void ()> invoke;
		std::exception_ptr error;
		bool done = false;
	};
	using Shared = std::shared_ptr<Job>;
	auto job = std::make_shared<Job> ();
	job->invoke = [&] {
		if (!running || !ui.caller_is_self () || PBD::EventLoop::get_event_loop_for_thread () != &ui) {
			throw std::runtime_error ("Session owner unavailable");
		}
		fn ();
	};

	GSource* source = g_idle_source_new ();
	g_source_set_callback (source, [] (gpointer opaque) -> gboolean {
		auto& work = **static_cast<Shared*> (opaque);
		std::lock_guard<std::mutex> guard (work.mutex);
		if (work.invoke) {
			try {
				work.invoke ();
			} catch (...) {
				work.error = std::current_exception ();
			}
			work.done = true;
			work.signal.notify_one ();
		}
		return G_SOURCE_REMOVE;
	}, new Shared (job), [] (gpointer opaque) { delete static_cast<Shared*> (opaque); });
	auto loop = ui.main_loop ();
	g_source_attach (source, loop ? loop->get_context ()->gobj () : nullptr);

	std::unique_lock<std::mutex> lock (job->mutex);
	auto const deadline = std::chrono::steady_clock::now () + std::chrono::seconds (2);
	while (!job->done && running && std::chrono::steady_clock::now () < deadline) {
		job->signal.wait_for (lock, std::chrono::milliseconds (10));
	}
	job->invoke = {};
	g_source_destroy (source);
	g_source_unref (source);
	if (!job->done) {
		throw std::runtime_error ("Session owner did not respond");
	}
	if (job->error) {
		std::rethrow_exception (job->error);
	}
}

} // namespace ArdourSurface
