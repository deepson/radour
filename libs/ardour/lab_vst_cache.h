// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#ifdef __linux__
#include <cerrno>
#include <string>
#include <utility>
#include "pbd/gstdio_compat.h"
#include "pbd/xml++.h"

namespace DAWLab {

// g_utime stamps the cache with whole seconds. A new VST wrapper and
// its scan result may have the same timestamp. Capture the module identity
// before discovery so replacement during a scan cannot validate a tie.
inline std::string
vst_stamp (GStatBuf const& s)
{
	using std::to_string;
	return to_string (s.st_dev) + "/" + to_string (s.st_ino) + "/" + to_string (s.st_size) +
	       "/" + to_string (s.st_mtim.tv_sec) + "/" + to_string (s.st_mtim.tv_nsec) +
	       "/" + to_string (s.st_ctim.tv_sec) + "/" + to_string (s.st_ctim.tv_nsec);
}

using VstWindowsPeers = std::pair<std::string, std::string>;

inline VstWindowsPeers
vst_windows_peers (std::string const& module)
{
	// Only the centralized yabridge layout. No filesystem probes for
	// ordinary native VSTs, including those with a nearby Windows build.
	using std::string;
	if (module.size () < 4 || module.compare (module.size () - 3, 3, ".so")) {
		return {};
	}
	if (module.find ("/.vst/yabridge/") != string::npos || module.find (".vst/yabridge/") == 0) {
		return {module.substr (0, module.size () - 3) + ".dll", {}};
	}
	if (module.find ("/.vst3/yabridge/") == string::npos && module.find (".vst3/yabridge/") != 0) {
		return {};
	}
	auto const pos = module.rfind (".vst3/Contents/");
	if (pos == string::npos) {
		return {};
	}
	auto const dir = pos + sizeof (".vst3/Contents/") - 1;
	auto const slash = module.rfind ('/');
	if (slash <= dir || slash + 4 >= module.size ()) {
		return {};
	}
	auto const arch = module.substr (dir, slash - dir);
	if (arch != "x86_64-linux" && arch != "i386-linux" && arch != "x86-linux") {
		return {};
	}
	// Linux bitness doesn't determine the Windows binary. A single
	// yabridge bundle can contain both (vst3_prefer_32bit).
	auto const contents = module.substr (0, dir);
	auto const name = module.substr (slash + 1, module.size () - slash - 4) + ".vst3";
	return {contents + "x86_64-win/" + name, contents + "x86-win/" + name};
}

inline std::string
vst_peer_stamp (std::string const& peer)
{
	GStatBuf link, target;
	if (g_lstat (peer.c_str (), &link)) {
		return errno == ENOENT ? "none" : "";
	}
	if (!S_ISLNK (link.st_mode)) {
		return "none";
	}
	if (g_stat (peer.c_str (), &target) || !S_ISREG (target.st_mode)) {
		return {}; // dangling or inaccessible link
	}
	return vst_stamp (link) + ":" + vst_stamp (target);
}

inline std::string
vst_windows_stamp (VstWindowsPeers const& peers)
{
	auto const first = vst_peer_stamp (peers.first);
	if (peers.second.empty () || first.empty ()) {
		return first;
	}
	auto const second = vst_peer_stamp (peers.second);
	if (second.empty ()) {
		return {};
	}
	return second == "none" ? first : first + "|" + second;
}

inline void
stamp_vst (XMLNode& root, std::string const& module)
{
	GStatBuf s;
	if (!g_stat (module.c_str (), &s)) {
		root.set_property ("dawlab-module-stat", vst_stamp (s));
	}
	auto const peers = vst_windows_peers (module);
	if (!peers.first.empty ()) {
		root.set_property ("dawlab-windows-stat", vst_windows_stamp (peers));
	}
}

inline bool
valid_vst_stamp (GStatBuf const& s, GStatBuf const& cache, XMLNode const& root, std::string const& module)
{
	if (s.st_mtime > cache.st_mtime) {
		return false;
	}
	std::string stamp;
	if (!root.get_property ("dawlab-module-stat", stamp)) {
		// Native cache files predate the metadata. Keep their strict check.
		if (s.st_mtime == cache.st_mtime) {
			return false;
		}
	} else if (stamp != vst_stamp (s)) {
		// Replacement can preserve mtime even across different seconds.
		return false;
	}
	auto const peers = vst_windows_peers (module);
	bool const recorded = root.get_property ("dawlab-windows-stat", stamp);
	if (peers.first.empty ()) {
		return !recorded;
	}
	auto const current = vst_windows_stamp (peers);
	// Old wrapper caches with a linked Windows module need one fresh scan.
	return recorded ? !current.empty () && current == stamp : current == "none";
}

} // namespace DAWLab
#endif
