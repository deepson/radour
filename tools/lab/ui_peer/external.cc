// SPDX-License-Identifier: GPL-3.0-or-later
// EQ10Q Stereo only. No GTK linkage and no DSP code in this LV2 ExternalUI.
#include "live.h"
#include "lv2_external_ui.h"
#include <spawn.h>
#include <dlfcn.h>
#include <filesystem>
#include <sys/wait.h>
#include <signal.h>
#include <chrono>
#include <memory>
#include <string>
#include <vector>

using namespace eq_live;
using Clock = std::chrono::steady_clock;

struct Proxy : lv2_external_ui {
	LV2UI_Write_Function write;
	LV2UI_Controller controller;
	void (*closed) (void*);
	std::string executable;
	Setup setup;
	int fd = -1;
	pid_t child = -1;
	bool generic = false, ready = false, active = false, fft = false;
	float values[64] {};
	uint64_t known = 0, pending = 0;
	Clock::time_point deadline;

	void disable_fft () {
		if (!fft) return;
		if (tracing ()) fprintf (stderr, "EQ9 fft off\n");
		fft = false;
		LV2_Atom_Object off {{sizeof (LV2_Atom_Object_Body), setup.ids[Object]}, {0, setup.ids[Off]}};
		write (controller, 62, sizeof off, setup.ids[Transfer], &off);
	}

	void stop () {
		ready = false;
		if (fd >= 0) {
			close (fd);
			fd = -1;
		}
		if (child <= 0) return;
		// Bound shutdown even if the vendor module stopped servicing its loop.
		for (unsigned i = 0; i < 20; ++i) {
			int status;
			const auto r = waitpid (child, &status, WNOHANG);
			if (r == child || (r < 0 && errno == ECHILD)) {
				child = -1;
				return;
			}
			usleep (1000);
		}
		kill (child, SIGKILL);
		while (waitpid (child, nullptr, 0) < 0 && errno == EINTR) {}
		child = -1;
	}

	bool launch (bool fallback) {
		generic = fallback;
		pending = known;
		// Do not inherit the DAW's library paths, GTK modules or other open files.
		std::vector<std::string> strings {"PATH=/usr/bin:/bin", "GDK_BACKEND=x11"};
		for (auto key : {"DISPLAY", "XAUTHORITY", "HOME", "LANG", "LC_ALL", "XDG_RUNTIME_DIR",
		                 "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "DAWLAB_EQ_TRACE", "NO_AT_BRIDGE"})
			if (auto value = std::getenv (key)) strings.emplace_back (std::string (key) + "=" + value);
		std::vector<char*> env;
		for (auto& s : strings) env.push_back (s.data ());
		env.push_back (nullptr);
		char native[] = "native", basic[] = "generic";
		char* args[] = {executable.data (), generic ? basic : native, nullptr};
		int pair[2];
		if (socketpair (AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, pair)) return false;
		posix_spawn_file_actions_t actions;
		int err = posix_spawn_file_actions_init (&actions);
		if (!err) {
			err = posix_spawn_file_actions_adddup2 (&actions, pair[1], channel);
			if (!err) err = posix_spawn_file_actions_addclosefrom_np (&actions, channel + 1);
			pid_t pid;
			if (!err) err = posix_spawn (&pid, executable.c_str (), &actions, nullptr, args, env.data ());
			if (!err) child = pid;
			posix_spawn_file_actions_destroy (&actions);
		}
		close (pair[1]);
		fd = pair[0];
		deadline = Clock::now () + std::chrono::seconds (6);
		if (err || !post (fd, Op::setup, 0, sizeof setup, 0, &setup)) {
			stop ();
			return false;
		}
		return true;
	}

	void flush () {
		if (!ready) return;
		for (unsigned i = 0; i < 64 && pending; ++i) {
			const auto bit = uint64_t (1) << i;
			if (!(pending & bit)) continue;
			if (!post (fd, Op::port, i, 4, 0, &values[i])) return;
			pending &= ~bit;
		}
	}

	bool dispatch (const Packet& p) {
		auto h = p.h;
		if (h.op == Op::ready && !ready) {
			ready = true;
			flush ();
			return post (fd, Op::show);
		}
		if (h.op != Op::port) return false;
		if (!h.format && h.size == 4) {
			float v;
			memcpy (&v, p.data, 4);
			if (!writable (h.index, v)) return false;
			if (tracing () && h.index == 2) fprintf (stderr, "EQ9 write %.4f\n", v);
			write (controller, h.index, 4, 0, &v);
			return true;
		}
		if (generic || h.index != 62 || h.format != setup.ids[Transfer] || !setup.command (p.data, h.size))
			return false;
		LV2_Atom_Object obj;
		memcpy (&obj, p.data, sizeof obj);
		if (obj.body.otype != setup.ids[Request]) fft = obj.body.otype == setup.ids[On];
		write (controller, h.index, h.size, h.format, p.data);
		return true;
	}

	int tick () {
		if (!active) return 0;
		bool user_close = false;
		bool failed = fd < 0 || (!ready && Clock::now () > deadline);
		Packet p;
		for (unsigned n = 0; !failed && n < 128; ++n) {
			int result = p.receive (fd);
			if (result == 0) break;
			if (result < 0) failed = true;
			else if (p.h.op == Op::closed) { user_close = true; break; }
			else failed = !dispatch (p);
		}
		if (!failed && !user_close) {
			flush ();
			return 0;
		}
		disable_fft ();
		stop ();
		if (failed && !generic) {
			fprintf (stderr, "EQ10Q: switching to separate generic controls\n");
			if (launch (true)) return 0;
		}
		active = false;
		if (tracing ()) fprintf (stderr, "EQ9 closed\n");
		closed (controller); // last access: the host may now release the UI
		return 1;
	}

	int poll_ui () {
		try { return tick (); } catch (...) { stop (); return 0; }
	}
	static void run_ui (lv2_external_ui* ui) {
		static_cast<Proxy*> (ui)->poll_ui ();
	}
	static void show_ui (lv2_external_ui* ui) {
		auto& self = *static_cast<Proxy*> (ui);
		if (self.active) {
			if (self.ready) post (self.fd, Op::show);
			return;
		}
		self.active = true;
		try { self.launch (false); } catch (...) { self.stop (); }
	}
	static void hide_ui (lv2_external_ui* ui) {
		auto& self = *static_cast<Proxy*> (ui);
		self.active = false;
		self.disable_fft ();
		self.stop ();
	}
	Proxy () : lv2_external_ui {run_ui, show_ui, hide_ui} {}
	~Proxy () { disable_fft (); stop (); }
};

static LV2UI_Handle instantiate (const LV2UI_Descriptor*, const char* uri, const char* bundle,
                                 LV2UI_Write_Function write, LV2UI_Controller controller,
                                 LV2UI_Widget* widget, const LV2_Feature* const* features) try
{
	if (!uri || strcmp (uri, plugin) || !bundle || *bundle != '/' || !features || !widget || !write) return nullptr;
	const lv2_external_ui_host* host = nullptr;
	LV2_URID_Map* map = nullptr;
	for (; *features; ++features) {
		if (!strcmp ((*features)->URI, LV2_EXTERNAL_UI_URI) || !strcmp ((*features)->URI, LV2_EXTERNAL_UI_KX__Host))
			host = static_cast<lv2_external_ui_host*> ((*features)->data);
		if (!strcmp ((*features)->URI, LV2_URID__map)) map = static_cast<LV2_URID_Map*> ((*features)->data);
	}
	if (!host || !host->ui_closed || !map || !map->map) return nullptr;
	auto self = std::make_unique<Proxy> ();
	// Only execute our own sibling, even if a different bundle is passed.
	namespace fs = std::filesystem;
	Dl_info origin {};
	if (!dladdr (external_ui, &origin) || !origin.dli_fname) return nullptr;
	auto dir = fs::canonical (origin.dli_fname).parent_path ();
	auto peer = dir / "eq10q-peer";
	if (!fs::equivalent (bundle, dir) || fs::is_symlink (peer) || !fs::is_regular_file (peer) ||
	    access (peer.c_str (), X_OK)) return nullptr;
	self->executable = peer.string ();
	self->write = write;
	self->controller = controller;
	self->closed = host->ui_closed;
	if (host->plugin_human_id) snprintf (self->setup.title, sizeof self->setup.title, "%s", host->plugin_human_id);
	for (unsigned i = 0; i < sizeof uris / sizeof *uris; ++i) {
		self->setup.ids[i] = map->map (map->handle, uris[i]);
		if (!self->setup.ids[i]) return nullptr;
	}
	*widget = static_cast<lv2_external_ui*> (self.get ());
	return self.release ();
} catch (...) { return nullptr; }

static void event (LV2UI_Handle handle, uint32_t port, uint32_t size, uint32_t format, const void* data)
{
	auto& self = *static_cast<Proxy*> (handle);
	if (!data) return;
	if (!format && size == 4 && (port <= 2 || (port >= 7 && port <= 60) || port == 63)) {
		float v;
		memcpy (&v, data, 4);
		if (!std::isfinite (v) || ((port < 57 || port == 63) && !writable (port, v))) return;
		self.values[port] = v;
		self.known |= uint64_t (1) << port;
		self.pending |= uint64_t (1) << port;
		if (tracing () && port == 2) fprintf (stderr, "EQ9 echo %.4f\n", v);
	} else if (self.fd >= 0 && !self.generic && port == 61 && format == self.setup.ids[Transfer] &&
	           self.setup.reply (data, size)) {
		// A full socket drops this analyzer frame rather than stalling the UI thread.
		post (self.fd, Op::port, port, size, format, data);
	}
}

static void cleanup (LV2UI_Handle handle) { delete static_cast<Proxy*> (handle); }
static int idle (LV2UI_Handle handle) {
	return static_cast<Proxy*> (handle)->poll_ui ();
}
static const void* extension (const char* uri) {
	static const LV2UI_Idle_Interface iface {idle};
	return !strcmp (uri, LV2_UI__idleInterface) ? &iface : nullptr;
}

LV2_SYMBOL_EXPORT const LV2UI_Descriptor* lv2ui_descriptor (uint32_t index)
{
	static const LV2UI_Descriptor descriptor {external_ui, instantiate, cleanup, event, extension};
	return index ? nullptr : &descriptor;
}
