// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_scan_paths.h"

#include <cstdint>
#include <filesystem>
#include <fstream>
#include <stdexcept>
#include <utility>
#include <vector>

#include <glib.h>
#include <nlohmann/json.hpp>
#include <sys/stat.h>
#include <unistd.h>

#ifndef DAWLAB_TEST_SCAN_PATHS
#include "ardour/rc_configuration.h"

#include <ytkmm/accelgroup.h>
#include <ytkmm/messagedialog.h>
#include <ytkmm/scrolledwindow.h>
#include <ytkmm/textview.h>
#endif

namespace DAWLab {
namespace {

namespace fs = std::filesystem;
using Json = nlohmann::json;

constexpr char vst2_suffix[] = "/home/.vst/yabridge";
constexpr char vst3_suffix[] = "/home/.vst3/yabridge";

void
require (bool condition, const char* message = "Не удалось подтвердить активную ревизию. Обновите просмотр.")
{
	if (!condition) throw std::runtime_error (message);
}

std::string
environment (const char* key)
{
	const char* value = g_getenv (key);
	return value ? value : "";
}

void
check_path (std::string const& value)
{
	require (!value.empty () && value.front () == '/' && value.compare (0, 2, "//") &&
	         value.find (':') == std::string::npos && g_utf8_validate (value.data (), value.size (), nullptr) &&
	         fs::path (value).lexically_normal ().string () == value, "Недопустимый путь профиля.");
	for (auto* p = value.c_str (); *p; p = g_utf8_next_char (p)) {
		const gunichar c = g_utf8_get_char (p);
		require (!g_unichar_iscntrl (c) && !(c >= 0x2028 && c <= 0x202e) && !(c >= 0x2066 && c <= 0x2069),
		         "В пути профиля есть управляющие символы.");
	}
}

std::string
sha256 (std::string const& bytes)
{
	auto* hex = g_compute_checksum_for_data (G_CHECKSUM_SHA256, reinterpret_cast<guchar const*> (bytes.data ()), bytes.size ());
	std::string hash (hex);
	g_free (hex);
	return hash;
}

std::string
load_file (fs::path const& path, size_t limit)
{
	std::error_code ec;
	require (fs::canonical (path, ec) == path && !ec && fs::is_regular_file (path, ec) && !ec);
	const auto size = fs::file_size (path, ec);
	require (!ec && size && size <= limit);
	std::ifstream file (path, std::ios::binary);
	std::string data (size, '\0');
	require (file.read (data.data (), size) && file.peek () == EOF && data.find ('\0') == std::string::npos);
	return data;
}

bool
revision_name (std::string const& name)
{
	return name.size () == 36 && name.compare (0, 4, "rev-") == 0 &&
	       name.find_first_not_of ("0123456789abcdef", 4) == std::string::npos;
}

struct Revision {
	std::string base;
	std::string digest;
};

// Match scan_windows.py's storage key and current.json. Never infer a
// registration from a suffix, a pasted path, or a stale scan response.
Revision
verify (ScanPaths const& paths)
{
	check_path (paths.root);
	check_path (paths.prefix);
	check_path (paths.wine);
	require (!paths.vst2.empty () || !paths.vst3.empty (), "Нет активных путей VST2 или VST3.");
	auto data = environment ("DAWLAB_WINDOWS_DATA_HOME");
	if (data.empty ()) data = environment ("XDG_DATA_HOME");
	if (data.empty ()) {
		const auto home = environment ("HOME");
		check_path (home);
		data = (fs::path (home) / ".local/share").string ();
	}
	check_path (data);
	for (auto const& component : fs::path (data)) {
		require (component != ".vst" && component != ".vst3" && component != "compatdata",
		         "Требуется отдельный каталог данных DAW Lab.");
	}
	// PBD::path_expand substitutes variables even inside absolute paths.
	for (size_t i = 0; i + 1 < data.size (); ++i) {
		require (data[i] != '$' || !(g_ascii_isalpha (data[i + 1]) || data[i + 1] == '_' || data[i + 1] == '{'),
		         "Ardour интерпретирует переменные в пути данных. Нельзя безопасно добавить этот путь.");
	}
	const auto key = sha256 (paths.root + '\0' + paths.prefix + '\0' + paths.wine);
	const auto base = fs::path (data) / "dawlab9/windows/scan" / key;
	struct stat st;
	require (!lstat (base.c_str (), &st) && S_ISDIR (st.st_mode) && st.st_uid == getuid () && !(st.st_mode & 0077),
	         "Не найден личный каталог активной ревизии. Повторите просмотр.");
	const auto marker = Json::parse (load_file (base / "current.json", 65536), nullptr, false);
	require (marker.is_object () && marker.at ("schema") == 1 && marker.at ("plugins").is_number_unsigned () &&
	         marker.at ("plugins") > 0);
	const fs::path profile = marker.at ("profile").get<std::string> ();
	require (profile.parent_path () == base && revision_name (profile.filename ().string ()));
	Json scan = Json::object ();
	auto directory = [&] (std::string const& path, const char* kind, const char* suffix) {
		if (path.empty ()) return;
		check_path (path);
		std::error_code ec;
		require (path == profile.string () + suffix && fs::canonical (path, ec) == path && !ec &&
		         fs::is_directory (path, ec) && !ec && !access (path.c_str (), R_OK | X_OK),
		         "Путь обёрток не принадлежит активной ревизии или недоступен. Обновите просмотр.");
		scan[kind] = path;
	};
	directory (paths.vst2, "vst2", vst2_suffix);
	directory (paths.vst3, "vst3", vst3_suffix);
	require (marker.at ("scan") == scan && marker.at ("plugins").get<uint64_t> () >= scan.size ());
	const auto bytes = load_file (profile / "profile.json", 16 * 1024 * 1024);
	const auto digest = sha256 (bytes);
	require (marker.at ("sha256") == digest);
	const auto manifest = Json::parse (bytes, nullptr, false);
	require (manifest.is_object () && manifest.at ("scan") == scan && manifest.at ("root") == paths.root &&
	         manifest.at ("profile") == profile.string () && manifest.at ("plugins") == marker.at ("plugins") &&
	         manifest.at ("environment").at ("WINEPREFIX") == paths.prefix);
	std::error_code ec;
	const auto loader = fs::canonical (paths.wine, ec);
	require (!ec && fs::is_regular_file (loader, ec) && !ec, "Проверьте выбранный Wine или Proton.");
	if (fs::path (paths.wine).filename () == "proton") {
		require (manifest.at ("proton").at ("script") == paths.wine && loader == paths.wine);
	} else {
		require (manifest.at ("environment").at ("WINELOADER") == loader.string ());
	}
	return {base.string (), digest};
}

// Only exact paths from this installation + prefix + runtime can be
// retired. Never resolve a user's other entries through the filesystem.
std::string
managed (std::string token, std::string const& base, std::string const& suffix)
{
	for (auto alias : {"~", "$HOME", "${HOME}", "$XDG_DATA_HOME", "${XDG_DATA_HOME}"}) {
		const auto lead = std::string (alias) + "/";
		if (token.compare (0, lead.size (), lead)) continue;
		auto expanded = environment (lead.find ("XDG") == std::string::npos ? "HOME" : "XDG_DATA_HOME");
		if (expanded.empty ()) return {};
		token = expanded + token.substr (lead.size () - 1);
		break;
	}
	if (token.empty () || token.front () != '/' || token.compare (0, 2, "//") == 0) return {};
	if (token.find ("/.") != std::string::npos || token.find ("//") != std::string::npos) {
		const fs::path path (token);
		for (auto const& part : path) if (part == "..") return {};
		token = path.lexically_normal ().string ();
	}
	while (!token.empty () && token.back () == '/') token.pop_back ();
	const auto start = base + "/";
	if (token.size () != start.size () + 36 + suffix.size () || token.compare (0, start.size (), start) ||
	    token.compare (start.size () + 36, suffix.size (), suffix) || !revision_name (token.substr (start.size (), 36))) {
		return {};
	}
	return token;
}

struct Change {
	std::string before, after;
	std::vector<std::string> retired;
	bool inserted = false;
};

Change
plan_change (std::string const& before, std::string const& base, std::string const& suffix, std::string const& target)
{
	require (target.empty () || before != "@default@", "Пути поиска ещё не инициализированы. Откройте менеджер плагинов и повторите.");
	Change change {before, {}, {}, false};
	bool placed = false;
	bool first = true;
	auto append = [&] (std::string const& path) {
		if (!first) change.after += ':';
		change.after += path;
		first = false;
	};
	for (size_t start = 0; !before.empty ();) {
		const auto end = before.find (':', start);
		const auto token = before.substr (start, end - start);
		const auto known = managed (token, base, suffix);
		if (known.empty ()) {
			append (token);
		} else if (!placed && !target.empty ()) {
			placed = true;
			if (known == target) {
				append (token);
			} else {
				append (target);
				change.inserted = true;
				change.retired.push_back (known);
			}
		} else {
			change.retired.push_back (known);
		}
		if (end == std::string::npos) break;
		start = end + 1;
	}
	if (!placed && !target.empty ()) {
		append (target);
		change.inserted = true;
	}
	return change;
}

enum class Outcome { Unchanged, Cancelled, Applied };

template<typename Config, typename Confirm>
Outcome
register_paths (Config& config, ScanPaths const& paths, Confirm confirm)
{
	const auto revision = verify (paths);
	const auto two = plan_change (config.get_plugin_path_lxvst (), revision.base, vst2_suffix, paths.vst2);
	const auto three = plan_change (config.get_plugin_path_vst3 (), revision.base, vst3_suffix, paths.vst3);
	if (two.before == two.after && three.before == three.after) return Outcome::Unchanged;
	if (!confirm (two, three)) return Outcome::Cancelled;
	require (verify (paths).digest == revision.digest, "Профиль обновился. Повторите просмотр.");
	const char* conflict = "Пути поиска изменились. Проверьте настройки и повторите.";
	require (config.get_plugin_path_lxvst () == two.before && config.get_plugin_path_vst3 () == three.before, conflict);
	// A setter notifies listeners synchronously. Check again before the
	// second write and roll back only changes that still belong to us.
	bool attempted2 = false;
	bool attempted3 = false;
	try {
		if (two.before != two.after) {
			attempted2 = true;
			require (config.set_plugin_path_lxvst (two.after) && config.get_plugin_path_lxvst () == two.after, conflict);
		}
		require (config.get_plugin_path_vst3 () == three.before, conflict);
		if (three.before != three.after) {
			attempted3 = true;
			require (config.set_plugin_path_vst3 (three.after), conflict);
		}
		require (config.get_plugin_path_lxvst () == two.after && config.get_plugin_path_vst3 () == three.after, conflict);
	} catch (...) {
		bool restored = true;
		try {
			if (attempted3 && config.get_plugin_path_vst3 () == three.after) {
				restored = config.set_plugin_path_vst3 (three.before);
			}
		} catch (...) { restored = false; }
		try {
			if (attempted2 && config.get_plugin_path_lxvst () == two.after) {
				restored = config.set_plugin_path_lxvst (two.before) && restored;
			}
		} catch (...) { restored = false; }
		require (restored, "Не удалось подтвердить откат. Проверьте оба пути поиска в настройках Ardour.");
		throw;
	}
	return Outcome::Applied;
}

std::string
summary (ScanPaths const& paths, Change const& two, Change const& three)
{
	std::string text;
	auto section = [&] (const char* format, Change const& change, std::string const& target) {
		text += std::string (format) + "\n";
		if (change.before == change.after) text += "Без изменений\n";
		for (auto const& path : change.retired) {
			text += (path == target ? "Убрать повтор записи\n" : "Убрать запись из поиска\n") + path + "\n";
		}
		if (change.inserted) text += "Добавить в поиск\n" + target + "\n";
		else if (!target.empty ()) text += "Уже в поиске\n" + target + "\n";
		text += "\n";
	};
	section ("Linux VST2", two, paths.vst2);
	section ("Дополнительные каталоги VST3", three, paths.vst3);
	return text + "Wine / Proton\n" + paths.wine + "\n\nПрефикс\n" + paths.prefix;
}

#ifndef DAWLAB_TEST_SCAN_PATHS
bool
confirm_paths (Gtk::Window& parent, std::string const& details)
{
	using namespace Gtk;
	Dialog dialog ("Добавить обёртки в поиск Ardour?", parent, true);
	dialog.property_destroy_with_parent () = true;
	dialog.set_default_size (740, 490);
	auto* box = dialog.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (10);
	Label scope ("Изменятся общие пути поиска для всех сессий. Файлы останутся на месте.",
	             ALIGN_LEFT, ALIGN_CENTER);
	scope.set_line_wrap (true);
	scope.set_max_width_chars (78);
	box->pack_start (scope, PACK_SHRINK);
	ScrolledWindow scroll;
	scroll.set_policy (POLICY_NEVER, POLICY_AUTOMATIC);
	TextView view;
	view.set_editable (false);
	view.set_wrap_mode (WRAP_CHAR);
	view.get_buffer ()->set_text (details);
	scroll.add (view);
	box->pack_start (scroll);
	Label warning ("При сканировании запускается код плагинов. Добавляйте только доверенные каталоги.\n"
	               "Для смены Wine перезапустите DAW Lab с выбранным профилем и повторите поиск.",
	               ALIGN_LEFT, ALIGN_CENTER);
	warning.set_line_wrap (true);
	warning.set_max_width_chars (88);
	box->pack_start (warning, PACK_SHRINK);
	auto* cancel = dialog.add_button ("Отмена", RESPONSE_CANCEL);
	dialog.add_button ("Применить пути поиска", RESPONSE_ACCEPT);
	dialog.set_default_response (RESPONSE_CANCEL);
	dialog.show_all_children ();
	cancel->grab_focus ();
	return dialog.run () == RESPONSE_ACCEPT;
}
#endif
} // namespace

#ifndef DAWLAB_TEST_SCAN_PATHS
void
show_scan_paths (Gtk::Window& parent, ScanPaths paths)
{
	using namespace Gtk;
	auto notify = [&] (std::string const& text, MessageType type) {
		MessageDialog message (parent, text, false, type, BUTTONS_OK, true);
		message.run ();
	};
	try {
		require (ARDOUR::Config != nullptr, "Настройки Ardour ещё недоступны.");
		const auto result = register_paths (*ARDOUR::Config, paths, [&] (Change const& two, Change const& three) {
			return confirm_paths (parent, summary (paths, two, three));
		});
		if (result == Outcome::Cancelled) return;
		const std::string text = result == Outcome::Applied ? "Пути поиска изменены." : "Пути уже добавлены.";
		notify (text + " Запустите DAW Lab с нужным Wine / Proton и префиксом, затем повторите поиск в менеджере плагинов.",
		        MESSAGE_INFO);
	} catch (Json::exception const&) {
		notify ("Повреждены данные профиля. Обновите просмотр.", MESSAGE_ERROR);
	} catch (std::exception const& error) {
		notify (error.what (), MESSAGE_ERROR);
	}
}
#endif
} // namespace DAWLab
