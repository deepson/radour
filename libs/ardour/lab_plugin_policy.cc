// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_plugin_policy.h"

#include <glib.h>

#include <algorithm>
#include <cerrno>
#include <cstdio>
#include <fcntl.h>
#include <iterator>
#include <memory>
#include <set>
#include <string_view>
#include <sys/file.h>
#include <sys/stat.h>
#include <unistd.h>

namespace DAWLab {
namespace {

using Policy = PluginPolicy;
using Status = Policy::Status;
using Host = Policy::Host;
using Overrides = std::map<Policy::Key, Policy::Override>;
using String = std::unique_ptr<gchar, decltype (&g_free)>;
using Strings = std::unique_ptr<gchar*, decltype (&g_strfreev)>;
using Ini = std::unique_ptr<GKeyFile, decltype (&g_key_file_free)>;

constexpr size_t max_bytes = 1024 * 1024;
constexpr size_t max_plugins = 1024;
constexpr char filename[] = "plugin-hosts.ini";
constexpr char absent[] = "missing";

bool
valid_text (std::string const& text, size_t limit)
{
	if (text.empty () || text.size () > limit || !g_utf8_validate (text.data (), text.size (), nullptr)) {
		return false;
	}
	bool visible = false;
	for (auto p = text.c_str (); *p; p = g_utf8_next_char (p)) {
		auto c = g_utf8_get_char (p);
		if (g_unichar_iscntrl (c) || c == 0x2028 || c == 0x2029) {
			return false;
		}
		visible |= !g_unichar_isspace (c);
	}
	return visible;
}

bool
absolute_path (std::string const& path)
{
	if (!valid_text (path, 4095) || path.front () != '/') {
		return false;
	}
	std::string_view rest (path);
	while (!rest.empty ()) {
		rest.remove_prefix (1);
		auto part = rest.substr (0, rest.find ('/'));
		if (part.empty () || part == "." || part == ".." || part.size () > 255) {
			return false;
		}
		rest.remove_prefix (part.size ());
	}
	return true;
}

Policy::Settings
merge (Policy::Settings settings, Policy::Override const& over)
{
	if (over.host) settings.host = *over.host;
	if (over.wine) settings.wine = *over.wine;
	if (over.prefix) settings.prefix = *over.prefix;
	if (over.dxvk) settings.dxvk = *over.dxvk;
	if (over.vkd3d) settings.vkd3d = *over.vkd3d;
	return settings;
}

bool
empty (Policy::Override const& over)
{
	return !over.host && !over.wine && !over.prefix && !over.dxvk && !over.vkd3d;
}

std::string
group_for (Policy::Key const& key)
{
	String id (g_base64_encode (reinterpret_cast<guchar const*> (key.second.data ()), key.second.size ()), g_free);
	return "Plugin " + key.first + " " + id.get ();
}

bool
parse_group (std::string const& group, Policy::Key& key)
{
	auto split = group.find (' ', 7);
	if (group.compare (0, 7, "Plugin ") || split == std::string::npos || split + 1 == group.size ()) {
		return false;
	}
	gsize length = 0;
	std::unique_ptr<guchar, decltype (&g_free)> decoded (g_base64_decode (group.c_str () + split + 1, &length), g_free);
	if (!length) {
		return false;
	}
	key = {group.substr (7, split - 7), std::string (reinterpret_cast<char const*> (decoded.get ()), length)};
	// GLib tolerates stray characters in Base64. Require one canonical spelling.
	return Policy::validate (key) == Status::Ok && group_for (key) == group;
}

void
put (GKeyFile* file, char const* group, Policy::Override const& over)
{
	if (over.host) g_key_file_set_string (file, group, "host", Policy::name (*over.host));
	if (over.wine) g_key_file_set_string (file, group, "wine", over.wine->c_str ());
	if (over.prefix) g_key_file_set_string (file, group, "prefix", over.prefix->c_str ());
	if (over.dxvk) g_key_file_set_boolean (file, group, "dxvk", *over.dxvk);
	if (over.vkd3d) g_key_file_set_boolean (file, group, "vkd3d", *over.vkd3d);
}

Status
encode (Policy::Settings const& defaults, Overrides const& overrides, std::string& data)
{
	Ini file (g_key_file_new (), g_key_file_free);
	String generation (g_uuid_string_random (), g_free);
	g_key_file_set_string (file.get (), "Policy", "version", "1");
	g_key_file_set_string (file.get (), "Policy", "generation", generation.get ());
	put (file.get (), "Defaults", {defaults.host, defaults.wine, defaults.prefix, defaults.dxvk, defaults.vkd3d});
	for (auto const& item : overrides) {
		put (file.get (), group_for (item.first).c_str (), item.second);
	}
	gsize length = 0;
	String text (g_key_file_to_data (file.get (), &length, nullptr), g_free);
	if (!text) {
		return Status::InvalidFile;
	}
	if (length > max_bytes) {
		return Status::LimitExceeded;
	}
	data.assign (text.get (), length);
	return Status::Ok;
}

Status
decode (std::string const& data, Policy::Settings& defaults, Overrides& overrides)
{
	Ini file (g_key_file_new (), g_key_file_free);
	if (!g_utf8_validate (data.data (), data.size (), nullptr) ||
	    !g_key_file_load_from_data (file.get (), data.data (), data.size (), G_KEY_FILE_KEEP_TRANSLATIONS, nullptr)) {
		return Status::InvalidFile;
	}
	gsize count = 0;
	Strings groups (g_key_file_get_groups (file.get (), &count), g_strfreev);
	if (count > max_plugins + 2) {
		return Status::LimitExceeded;
	}
	if (!g_key_file_has_group (file.get (), "Policy") || !g_key_file_has_group (file.get (), "Defaults")) {
		return Status::InvalidFile;
	}
	// GKeyFile silently merges repeated sections. Reject ambiguous input.
	size_t headers = 0;
	for (size_t pos = 0; pos < data.size ();) {
		auto const first = data.find_first_not_of (" \t\r", pos);
		if (first == std::string::npos) break;
		headers += data[first] == '[';
		auto const end = data.find ('\n', first);
		if (end == std::string::npos) break;
		pos = end + 1;
	}
	if (headers != count) {
		return Status::InvalidFile;
	}

	for (size_t i = 0; i < count; ++i) {
		char const* section = groups.get ()[i];
		std::string_view group (section);
		Policy::Override over;
		gsize n = 0;
		Strings keys (g_key_file_get_keys (file.get (), section, &n, nullptr), g_strfreev);
		if (!n || n > 5 || (group == "Policy" && n != 2) || (group == "Defaults" && n != 5)) {
			return Status::InvalidFile;
		}
		std::set<std::string_view> seen;
		for (size_t j = 0; j < n; ++j) {
			auto field = keys.get ()[j];
			std::string_view name (field);
			GError* error = nullptr;
			String text (g_key_file_get_string (file.get (), section, field, &error), g_free);
			if (error || !text || !seen.insert (name).second) {
				g_clear_error (&error);
				return Status::InvalidFile;
			}
			std::string value (text.get ());
			if (group == "Policy") {
				if (name == "version") {
					if (value != "1") return Status::UnsupportedVersion;
				} else if (name != "generation" || !g_uuid_string_is_valid (text.get ())) {
					return Status::InvalidFile;
				}
			} else if (name == "host") {
				over.host = Policy::parse_host (value);
				if (!over.host) return Status::InvalidHost;
			} else if (name == "wine") {
				over.wine = value;
			} else if (name == "prefix") {
				over.prefix = value;
			} else if ((name == "dxvk" || name == "vkd3d") && (value == "true" || value == "false")) {
				(name == "dxvk" ? over.dxvk : over.vkd3d) = value == "true";
			} else {
				return Status::InvalidFile;
			}
		}
		if (group == "Policy") continue;
		auto settings = merge ({}, over);
		auto status = Policy::validate (settings);
		if (status != Status::Ok) return status;
		if (group == "Defaults") {
			defaults = settings;
		} else {
			Policy::Key key;
			if (!parse_group (section, key) || !overrides.emplace (key, over).second) {
				return Status::InvalidKey;
			}
		}
	}
	return Status::Ok;
}

struct Fd {
	explicit Fd (int fd) : value (fd) {}
	~Fd () { if (value >= 0) ::close (value); }
	Fd (Fd const&) = delete;
	Fd& operator= (Fd const&) = delete;
	int value;
};

std::string
revision_of (std::string const& data)
{
	String hash (g_compute_checksum_for_data (G_CHECKSUM_SHA256,
	             reinterpret_cast<guchar const*> (data.data ()), data.size ()), g_free);
	return hash.get ();
}

Status
read_current (int dir, std::string& data, std::string& revision)
{
	struct stat info;
	if (::fstat (dir, &info) || info.st_uid != ::geteuid ()) {
		return Status::InvalidProfile;
	}
	if (::fstatat (dir, filename, &info, AT_SYMLINK_NOFOLLOW)) {
		if (errno != ENOENT) return Status::IoError;
		revision = absent;
		return Status::Ok;
	}
	if (!S_ISREG (info.st_mode) || info.st_uid != ::geteuid () || info.st_nlink != 1) {
		return Status::InvalidFile;
	}
	Fd file (::openat (dir, filename, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK));
	if (file.value < 0 || ::fstat (file.value, &info)) return Status::IoError;
	if (!S_ISREG (info.st_mode) || info.st_uid != ::geteuid () || info.st_nlink != 1) {
		return Status::InvalidFile;
	}
	char buffer[8192];
	for (;;) {
		auto n = ::read (file.value, buffer, sizeof buffer);
		if (n < 0 && errno == EINTR) continue;
		if (n < 0) return Status::IoError;
		if (!n) break;
		if (data.size () + n > max_bytes) return Status::LimitExceeded;
		data.append (buffer, n);
	}
	revision = revision_of (data);
	return Status::Ok;
}

Status
compare_revision (int dir, std::string const& expected)
{
	std::string data, current;
	auto status = read_current (dir, data, current);
	if (status != Status::Ok) return status;
	return expected == current ? Status::Ok : Status::Conflict;
}

Status
atomic_save (int dir, std::string const& expected, std::string const& data)
{
	// A lock on the stable directory inode survives replacement of the INI.
	// All participants compare the actual bytes under this lock, not mtime.
	if (::flock (dir, LOCK_EX | LOCK_NB)) {
		return errno == EWOULDBLOCK ? Status::Busy : Status::IoError;
	}
	auto status = compare_revision (dir, expected);
	if (status != Status::Ok) return status;

	String nonce (g_uuid_string_random (), g_free);
	std::string tmp = std::string (".plugin-hosts.") + nonce.get ();
	Fd file (::openat (dir, tmp.c_str (), O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC | O_NOFOLLOW, 0600));
	if (file.value < 0) return Status::IoError;
	auto discard = [&] (Status reason) {
		::unlinkat (dir, tmp.c_str (), 0);
		return reason;
	};
	for (size_t written = 0; written < data.size ();) {
		auto n = ::write (file.value, data.data () + written, data.size () - written);
		if (n < 0 && errno == EINTR) continue;
		if (n <= 0) return discard (Status::IoError);
		written += n;
	}
	if (::fsync (file.value)) return discard (Status::IoError);
	if (::close (std::exchange (file.value, -1))) return discard (Status::IoError);
	// Also detect an external editor which saved during the temporary write.
	status = compare_revision (dir, expected);
	if (status != Status::Ok) return discard (status);
	if (::renameat (dir, tmp.c_str (), dir, filename)) return discard (Status::IoError);
	return ::fsync (dir) ? Status::DurabilityUnknown : Status::Ok;
}

} // namespace

PluginPolicy::PluginPolicy ()
{
	auto const xdg = g_getenv ("XDG_CONFIG_HOME");
	auto const home = g_getenv ("HOME");
	bool const use_xdg = xdg && *xdg;
	std::string base = use_xdg ? xdg : (home ? home : "");
	while (!base.empty () && base.back () == '/') base.pop_back ();
	if (base.empty ()) return;
	if (!use_xdg) base += "/.config";
	auto const path = base + "/dawlab9/" + filename;
	if (absolute_path (path)) _path = path;
}

PluginPolicy::Status
PluginPolicy::load ()
{
	_state = Status::NotLoaded;
	_revision.clear ();
	_defaults = {};
	_overrides.clear ();
	if (_path.empty ()) return _state = Status::InvalidProfile;
	auto folder = _path.substr (0, _path.rfind ('/'));
	Fd dir (::open (folder.c_str (), O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW));
	if (dir.value < 0) {
		if (errno != ENOENT) return _state = Status::InvalidProfile;
		_revision = absent;
		return _state = Status::Ok;
	}
	std::string data, revision;
	_state = read_current (dir.value, data, revision);
	if (_state != Status::Ok) return _state;
	if (revision != absent) {
		Settings defaults;
		Overrides overrides;
		_state = decode (data, defaults, overrides);
		if (_state != Status::Ok) return _state;
		_defaults = std::move (defaults);
		_overrides = std::move (overrides);
	}
	_revision = revision;
	return _state;
}

PluginPolicy::Status
PluginPolicy::save ()
{
	if (_state != Status::Ok) return _state;
	std::string data;
	auto result = encode (_defaults, _overrides, data);
	if (result != Status::Ok) return result;
	auto folder = _path.substr (0, _path.rfind ('/'));
	if (_revision == absent && g_mkdir_with_parents (folder.c_str (), 0700)) return Status::InvalidProfile;
	Fd dir (::open (folder.c_str (), O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW));
	if (dir.value < 0) {
		if (errno == ENOENT) return _state = Status::Conflict;
		return Status::InvalidProfile;
	}
	result = atomic_save (dir.value, _revision, data);
	if (result == Status::Ok || result == Status::DurabilityUnknown) {
		_revision = revision_of (data);
	} else if (result == Status::Conflict) {
		// Do not authorize an old target after detecting a newer policy.
		_state = result;
	}
	return result;
}

PluginPolicy::Status
PluginPolicy::validate (Key const& key)
{
	static std::string const formats[] = {
		"AudioUnit", "LADSPA", "LV2", "Windows_VST", "LXVST", "MacVST",
		"Lua", "VST3", "Windows_VST3", "CLAP"
	};
	if (std::find (std::begin (formats), std::end (formats), key.first) == std::end (formats) ||
	    !valid_text (key.second, 1024)) {
		return Status::InvalidKey;
	}
	return Status::Ok;
}

PluginPolicy::Status
PluginPolicy::validate (Settings const& settings)
{
	if (settings.host != Host::Auto && settings.host != Host::Bridge && settings.host != Host::InProcess) {
		return Status::InvalidHost;
	}
	if (!settings.wine.empty () && !absolute_path (settings.wine)) return Status::InvalidWine;
	if (!settings.prefix.empty () && !absolute_path (settings.prefix)) return Status::InvalidPrefix;
	return Status::Ok;
}

PluginPolicy::Override
PluginPolicy::get_override (Key const& key) const
{
	auto it = _overrides.find (key);
	return it == _overrides.end () ? Override {} : it->second;
}

PluginPolicy::Settings
PluginPolicy::effective (Key const& key) const
{
	return merge (_defaults, get_override (key));
}

PluginPolicy::Status
PluginPolicy::set_defaults (Settings const& defaults)
{
	if (_state != Status::Ok) return _state;
	auto status = validate (defaults);
	if (status == Status::Ok) _defaults = defaults;
	return status;
}

PluginPolicy::Status
PluginPolicy::set_override (Key const& key, Override const& over)
{
	if (_state != Status::Ok) return _state;
	if (validate (key) != Status::Ok) return Status::InvalidKey;
	if (empty (over)) {
		_overrides.erase (key);
		return Status::Ok;
	}
	auto status = validate (merge (_defaults, over));
	if (status != Status::Ok) return status;
	if (_overrides.size () >= max_plugins && !_overrides.count (key)) return Status::LimitExceeded;
	_overrides[key] = over;
	return Status::Ok;
}

PluginPolicy::Status
PluginPolicy::reset_override (Key const& key)
{
	return set_override (key, {});
}

PluginPolicy::Status
PluginPolicy::reset_defaults ()
{
	return set_defaults ({});
}

PluginPolicy::Status
PluginPolicy::reset_all ()
{
	if (_state != Status::Ok) return _state;
	_defaults = {};
	_overrides.clear ();
	return Status::Ok;
}

PluginPolicy::Decision
PluginPolicy::resolve (Key const& key, Runtime const& runtime) const
{
	Decision result;
	result.status = _state == Status::Ok ? validate (key) : _state;
	if (result.status != Status::Ok) return result;
	result.settings = effective (key);
	result.windows = runtime.windows || key.first == "Windows_VST" || key.first == "Windows_VST3";
	result.host = result.windows || result.settings.host == Host::Bridge ? Host::Bridge : Host::InProcess;
	if (result.host == Host::Bridge && !runtime.bridge_available) {
		result.status = Status::BridgeUnavailable;
	} else if (result.windows && !runtime.wine_available) {
		result.status = Status::WineUnavailable;
	} else if (result.windows && !runtime.prefix_available) {
		result.status = Status::PrefixUnavailable;
	}
	return result;
}

char const*
PluginPolicy::name (Host host)
{
	switch (host) {
	case Host::Auto: return "Auto";
	case Host::InProcess: return "InProcess";
	case Host::Bridge: return "Bridge";
	}
	return "InvalidHost";
}

std::optional<PluginPolicy::Host>
PluginPolicy::parse_host (std::string const& value)
{
	for (auto h : {Host::Auto, Host::InProcess, Host::Bridge}) {
		if (value == name (h)) return h;
	}
	return std::nullopt;
}

char const*
PluginPolicy::name (Status status)
{
#define POLICY_STATUS(s) case Status::s: return #s
	switch (status) {
	POLICY_STATUS (Ok);
	POLICY_STATUS (NotLoaded);
	POLICY_STATUS (InvalidKey);
	POLICY_STATUS (InvalidHost);
	POLICY_STATUS (InvalidWine);
	POLICY_STATUS (InvalidPrefix);
	POLICY_STATUS (InvalidProfile);
	POLICY_STATUS (InvalidFile);
	POLICY_STATUS (UnsupportedVersion);
	POLICY_STATUS (LimitExceeded);
	POLICY_STATUS (Conflict);
	POLICY_STATUS (Busy);
	POLICY_STATUS (IoError);
	POLICY_STATUS (DurabilityUnknown);
	POLICY_STATUS (BridgeUnavailable);
	POLICY_STATUS (WineUnavailable);
	POLICY_STATUS (PrefixUnavailable);
	}
#undef POLICY_STATUS
	return "Unknown";
}

} // namespace DAWLab
