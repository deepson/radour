// SPDX-License-Identifier: GPL-3.0-or-later
#include "wire.h"
#include "lv2_external_ui.h"
#include <chrono>
#include <dlfcn.h>
#include <filesystem>
#include <memory>
#include <signal.h>
#include <spawn.h>
#include <string>
#include <sys/wait.h>
#include <vector>

#ifdef DAWLAB_CALF_DEESSER
#include "deesser/rate.h"
#endif

using namespace calf_ui;
using Clock = std::chrono::steady_clock;

struct Proxy : lv2_external_ui {
	LV2UI_Controller controller;
	LV2UI_Write_Function write;
	void (*closed) (void*);
	std::string directory, executable;
	unsigned rate = 0;
	char title[256] {};
	pid_t child = -1;
	int fd = -1;
	bool active = false, generic = false, ready = false, present = false;
	Clock::time_point deadline;
	Frame state;
	uint32_t known = 0;

	void stop () {
		if (fd >= 0) close (fd);
		fd = -1;
		ready = false;
		if (child <= 0) return;
		for (int n = 0; n < 25; ++n) {
			auto r = waitpid (child, nullptr, WNOHANG);
			if (r == child || (r < 0 && errno == ECHILD)) { child = -1; return; }
			usleep (1000);
		}
		kill (child, SIGKILL);
		while (waitpid (child, nullptr, 0) < 0 && errno == EINTR) {}
		child = -1;
	}

	bool launch (bool basic) {
		generic = basic;
		state.mask = known;
		present = true;
		// Avoid the host's YTK, GTK modules and any Calf profile or theme overrides.
		std::vector<std::string> vars {"PATH=/usr/bin:/bin", "GDK_BACKEND=x11", "HOME=/nonexistent",
		                                "GTK2_RC_FILES=/dev/null", "NO_AT_BRIDGE=1"};
		for (auto key : {"DISPLAY", "XAUTHORITY", "LANG", "LC_ALL", "DAWLAB_CALF_TRACE"})
			if (auto value = getenv (key)) vars.emplace_back (std::string (key) + "=" + value);
		if (auto runtime = getenv ("XDG_RUNTIME_DIR"))
			vars.emplace_back (std::string ("XDG_CACHE_HOME=") + runtime + "/dawlab-" + slug);
		if (rate) vars.emplace_back ("DAWLAB_CALF_RATE=" + std::to_string (rate));
		std::vector<char*> env;
		for (auto& s : vars) env.push_back (s.data ());
		env.push_back (nullptr);
		char native[] = "native", fallback[] = "generic";
		char* args[] = {executable.data (), generic ? fallback : native, nullptr};
		int pair[2];
		if (socketpair (AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, pair)) return false;
		posix_spawn_file_actions_t actions;
		int err = posix_spawn_file_actions_init (&actions);
		if (!err) {
			err = posix_spawn_file_actions_addchdir_np (&actions, directory.c_str ());
			if (!err) err = posix_spawn_file_actions_adddup2 (&actions, pair[1], channel);
			if (!err) err = posix_spawn_file_actions_addclosefrom_np (&actions, channel + 1);
			pid_t pid;
			if (!err) err = posix_spawn (&pid, executable.c_str (), &actions, nullptr, args, env.data ());
			if (!err) child = pid;
			posix_spawn_file_actions_destroy (&actions);
		}
		close (pair[1]);
		fd = pair[0];
		deadline = Clock::now () + std::chrono::seconds (6);
		if (err || send (fd, title, sizeof title, MSG_NOSIGNAL | MSG_DONTWAIT) != sizeof title) {
			stop ();
			return false;
		}
		return true;
	}

	int pump () {
		if (!active) return 0;
		bool failed = fd < 0 || (!ready && Clock::now () >= deadline);
		for (unsigned n = 0; !failed && n < 64; ++n) {
			Frame f;
			int result = f.read_from (fd, true);
			if (!result) {
				if (ready) {
					if (state.mask && !state.send_to (fd)) return 0;
					state.mask = 0;
					if (present && Frame {Op::present}.send_to (fd)) present = false;
				}
				return 0;
			}
			if (result < 0) { failed = true; break; }
			if (f.op == Op::closed) break;
			if (f.op == Op::ready && !ready) { ready = true; continue; }
			if (!ready || f.op != Op::update) { failed = true; break; }
			for (unsigned i = first; i < end; ++i) {
				if (!(f.mask & (1u << i))) continue;
#ifdef DAWLAB_CALF_DEESSER
				if (trace () && i == 15) fprintf (stderr, "%s split write %.9g\n", prefix, f.value[i]);
#endif
				if (trace () && i == threshold) fprintf (stderr, "%s write %.9g\n", prefix, f.value[i]);
				write (controller, i, sizeof (float), 0, &f.value[i]);
			}
			if (n == 63) return 0;
		}
		stop ();
		if (failed && !generic) {
			fprintf (stderr, "%s: switching to separate generic controls\n", model);
			try { if (launch (true)) return 0; } catch (...) { stop (); }
		}
		active = false;
		if (trace ()) fprintf (stderr, "%s closed\n", prefix);
		closed (controller);
		return 1;
	}

	static void run_ui (lv2_external_ui* ui) { static_cast<Proxy*> (ui)->pump (); }
	static void show_ui (lv2_external_ui* ui) {
		auto& self = *static_cast<Proxy*> (ui);
		if (self.active) { self.present = true; return; }
		self.active = true;
		try { self.launch (false); } catch (...) { self.stop (); }
	}
	static void hide_ui (lv2_external_ui* ui) {
		auto& self = *static_cast<Proxy*> (ui);
		self.active = false;
		self.stop ();
	}
	Proxy () : lv2_external_ui {run_ui, show_ui, hide_ui} {}
	~Proxy () { stop (); }
};

static LV2UI_Handle instantiate (const LV2UI_Descriptor*, const char* uri, const char* bundle,
                                 LV2UI_Write_Function write, LV2UI_Controller controller,
                                 LV2UI_Widget* widget, const LV2_Feature* const* features) try {
	if (!uri || strcmp (uri, plugin) || !bundle || *bundle != '/' || !write || !widget || !features) return nullptr;
#ifdef DAWLAB_CALF_DEESSER
	const auto rate = sample_rate (features);
#endif
	const lv2_external_ui_host* host = nullptr;
	for (; *features; ++features)
		if (!strcmp ((*features)->URI, LV2_EXTERNAL_UI_KX__Host) || !strcmp ((*features)->URI, LV2_EXTERNAL_UI_URI))
			host = static_cast<lv2_external_ui_host*> ((*features)->data);
	if (!host || !host->ui_closed) return nullptr;
	namespace fs = std::filesystem;
	Dl_info origin {};
	if (!dladdr (external, &origin) || !origin.dli_fname) return nullptr;
	auto dir = fs::canonical (origin.dli_fname).parent_path ();
	auto peer = dir / (std::string (slug) + "-peer");
	if (!fs::equivalent (bundle, dir) || fs::is_symlink (peer) || !fs::is_regular_file (peer) ||
	    access (peer.c_str (), X_OK)) return nullptr;
	auto self = std::make_unique<Proxy> ();
#ifdef DAWLAB_CALF_DEESSER
	self->rate = rate;
#endif
	self->directory = dir.string ();
	self->executable = peer.string ();
	self->controller = controller;
	self->write = write;
	self->closed = host->ui_closed;
	if (host->plugin_human_id) snprintf (self->title, sizeof self->title, "%s", host->plugin_human_id);
	*widget = static_cast<lv2_external_ui*> (self.get ());
	return self.release ();
} catch (...) { return nullptr; }

static void event (LV2UI_Handle handle, uint32_t port, uint32_t size, uint32_t format, const void* data) {
	if (!data || size != sizeof (float) || format) return;
	float v;
	memcpy (&v, data, size);
	if (!valid (port, v, false)) return;
	auto& self = *static_cast<Proxy*> (handle);
	self.state.set (port, v);
	self.known |= 1u << port;
	if (trace () && port == threshold) fprintf (stderr, "%s host %.9g\n", prefix, v);
}

static void cleanup (LV2UI_Handle handle) { delete static_cast<Proxy*> (handle); }
static int idle (LV2UI_Handle handle) { return static_cast<Proxy*> (handle)->pump (); }
static const void* extension (const char* uri) {
	static const LV2UI_Idle_Interface iface {idle};
	return !strcmp (uri, LV2_UI__idleInterface) ? &iface : nullptr;
}

LV2_SYMBOL_EXPORT const LV2UI_Descriptor* lv2ui_descriptor (uint32_t index) {
	static const LV2UI_Descriptor d {external, instantiate, cleanup, event, extension};
	return index ? nullptr : &d;
}
