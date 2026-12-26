// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_plugin_guard.h"

#include <glib.h>
#include <algorithm>
#include <cstring>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#ifndef DAWLAB_GUARD_STANDALONE
#include "ardour/audioengine.h"
#include "ardour/plugin.h"
#include "pbd/error.h"
#endif

namespace DAWLab {
namespace {

using Result = PluginPolicy::Result;
thread_local PluginGuard::Lookup* current_lookup = nullptr;

char const*
format (ARDOUR::PluginType type)
{
	switch (type) {
	case ARDOUR::LADSPA: return "LADSPA";
	case ARDOUR::LV2:    return "LV2";
	case ARDOUR::LXVST:  return "LXVST";
	case ARDOUR::VST3:   return "VST3";
	default:             return nullptr;
	}
}

// A centralized yabridgectl wrapper can be a plain copy of a chainloader.
// Compare bytes against the installed reference for this format, without
// dlopen, executing tools, trusting a plugin name or following a Windows DLL.
struct File {
	int fd = -1;
	off_t size = 0;

	explicit File (std::string const& path)
	{
		struct stat st;
		if (path.empty () || path.front () != '/' || path.find ('\0') != std::string::npos ||
		    ::stat (path.c_str (), &st) || !S_ISREG (st.st_mode)) return;
		fd = ::open (path.c_str (), O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOCTTY);
		if (fd >= 0 && !::fstat (fd, &st) && S_ISREG (st.st_mode) &&
		    st.st_size >= 64 && st.st_size <= 64 * 1024 * 1024) {
			size = st.st_size;
		}
	}
	~File () { if (fd >= 0) ::close (fd); }
	File (File const&) = delete;
	File& operator= (File const&) = delete;

	bool matches (std::string const& path) const
	{
		File ref (path);
		if (!size || size != ref.size) return false;
		char a[8192], b[8192];
		for (off_t pos = 0; pos < size;) {
			ssize_t const n = std::min<off_t> (sizeof a, size - pos);
			if (::pread (fd, a, n, pos) != n || ::pread (ref.fd, b, n, pos) != n ||
			    (pos == 0 && std::memcmp (a, "\177ELF", 4)) || std::memcmp (a, b, n)) return false;
			pos += n;
		}
		return true;
	}
};

bool
yabridge (ARDOUR::PluginType type, std::string const& path)
{
	if (type != ARDOUR::LXVST && type != ARDOUR::VST3) return false;
	File module (path);
	if (!module.size) return false;
	std::string const suffix = type == ARDOUR::LXVST ? "vst2.so" : "vst3.so";
	auto matches = [&] (std::string const& dir) {
		return !dir.empty () && dir.front () == '/' &&
		       (module.matches (dir + "/libyabridge-chainloader-" + suffix) ||
		        module.matches (dir + "/libyabridge-" + suffix));
	};

	// A bundle can pin an exclusive directory instead of searching the
	// current user's yabridge installation and standard Linux locations.
	if (auto dir = g_getenv ("DAWLAB_YABRIDGE_LIBDIR")) return matches (dir);
	auto data = g_getenv ("XDG_DATA_HOME");
	auto home = g_getenv ("HOME");
	if (data && *data) {
		if (matches (std::string (data) + "/yabridge")) return true;
	} else if (home && *home && matches (std::string (home) + "/.local/share/yabridge")) {
		return true;
	}
	for (std::string const dir : {"/usr/lib", "/usr/lib64", "/usr/local/lib", "/usr/local/lib64",
	                              "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu"}) {
		if (matches (dir) || matches (dir + "/yabridge")) return true;
	}
	return false;
}

} // namespace

PluginGuard::Lookup::Lookup () noexcept
	: _previous (current_lookup)
{
	current_lookup = this;
}

PluginGuard::Lookup::~Lookup ()
{
	current_lookup = _previous;
}

PluginGuard::Decision
PluginGuard::check (bool process_thread, ARDOUR::PluginType type, std::string const& id,
                    std::string const& module, bool internal)
{
	if (process_thread) return {Reason::ProcessThread, Result::NotLoaded};
	char const* fmt = format (type);
	// SurroundReturn requires these hidden processors. They are not inserts
	// and that path throws if the processor is replaced with a null pointer.
	if (!fmt || (type == ARDOUR::LV2 && internal &&
	             (id == "urn:ardour:a-vapor" || id == "urn:ardour:a-atmos"))) {
		return {Reason::OutsideScope, Result::Ok};
	}

	PluginPolicy policy;
	auto const status = policy.load ();
	if (status != Result::Ok) return {Reason::PolicyError, status};
	// Invalid legacy IDs cannot have a per-ID override. Still enforce defaults.
	PluginPolicy::Key const key {fmt, id};
	auto const host = PluginPolicy::validate (key) == Result::Ok
	                      ? policy.effective (key).host : policy.defaults ().host;
	if (host != PluginPolicy::Host::Bridge) return {Reason::StandardLoader, Result::Ok};
	if (yabridge (type, module)) return {Reason::Yabridge, Result::Ok};
	return {Reason::NativeBridgeUnavailable, Result::BridgeUnavailable};
}

#ifndef DAWLAB_GUARD_STANDALONE
bool
PluginGuard::allow (ARDOUR::PluginInfo const& info)
{
	auto const engine = ARDOUR::AudioEngine::instance ();
	if (!engine || engine->in_process_thread ()) return false;
	auto const d = check (false, info.type, info.unique_id, info.path, info.is_internal ());
	if (d.allowed ()) return true;

	if (current_lookup) current_lookup->_denied = true;

	char const* fmt = format (info.type);
	std::string const id = PluginPolicy::validate ({fmt, info.unique_id}) == Result::Ok
	                           ? info.unique_id : "?";
	std::string const name = info.name != id && PluginPolicy::validate ({fmt, info.name}) == Result::Ok
	                             ? " («" + info.name + "»)" : "";
	PBD::warning << "DAW Lab [" << PluginPolicy::name (d.status) << "] " << fmt << " " << id << name
	             << (d.reason == Reason::NativeBridgeUnavailable
	                     ? " — выбран Bridge, но отдельный хост недоступен. Загрузка в основном процессе запрещена."
	                     : " — не удалось прочитать plugin-hosts.ini. Загрузка плагина отменена.")
	             << endmsg;
	return false;
}
#endif

} // namespace DAWLab
