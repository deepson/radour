// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_scan_windows.h"
#include "lab_scan_paths.h"
#include "lab_plugin_policy.h"

#include <cerrno>
#include <cstdint>
#include <filesystem>
#include <functional>
#include <memory>
#include <optional>
#include <set>
#include <stdexcept>
#include <utility>
#include <vector>

#include <fcntl.h>
#include <poll.h>
#include <spawn.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#include <gio/gio.h>
#include <nlohmann/json.hpp>

#ifndef DAWLAB_TEST_SCAN_DIALOG
#include <ytkmm/accelgroup.h>
#include <ytkmm/clipboard.h>
#include <ytkmm/filechooserdialog.h>
#include <ytkmm/entry.h>
#include <ytkmm/messagedialog.h>
#include <ytkmm/scrolledwindow.h>
#include <ytkmm/textview.h>
#endif

namespace DAWLab {
namespace {

namespace fs = std::filesystem;
using Json = nlohmann::json;
using Strings = std::vector<std::string>;

void
check (bool condition, const char* message = "Некорректный ответ dawlab-scan-windows.")
{
	if (!condition) throw std::runtime_error (message);
}

std::string
path_text (std::string const& text)
{
	check (!text.empty () && text.front () == '/' && text.compare (0, 2, "//") &&
	       g_utf8_validate (text.data (), text.size (), nullptr) && text.find (':') == std::string::npos &&
	       fs::path (text).lexically_normal ().string () == text, "Требуется абсолютный путь без двоеточий и переходов.");
	for (auto* p = text.c_str (); *p; p = g_utf8_next_char (p)) {
		const gunichar c = g_utf8_get_char (p);
		check (!g_unichar_iscntrl (c) && !(c >= 0x2028 && c <= 0x202e) && !(c >= 0x2066 && c <= 0x2069),
		       "В пути есть управляющие символы.");
	}
	return text;
}

struct Plan {
	std::string helper, root, data, home, wine, prefix;
	bool custom_wine, custom_prefix;
	std::string config, startup, digest;

	Strings command (bool sync) const
	{
		Strings args {helper};
		if (!startup.empty ()) {
			args.push_back ("--" + startup);
			if (startup == "remember") {
				args.insert (args.end (), {"--wine", wine, "--prefix", prefix, "--confirm-sha256", digest});
			}
			return args;
		}
		if (custom_prefix) args.insert (args.end (), {"--prefix", prefix});
		if (custom_wine) args.insert (args.end (), {"--wine", wine});
		if (sync) args.push_back ("--sync");
		return args;
	}

	std::string description () const
	{
		return std::string (custom_wine ? "Wine / Proton" : "Комплектный Wine") + "\n" + wine +
		       (custom_prefix ? "\n\nПрефикс" : "\n\nПрефикс DAW Lab") + "\n" + prefix;
	}
};

Plan
load_plan (PluginPolicy::Key const& key, const std::optional<InstalledWindowsProfile>& installed = {})
{
	auto env = [] (const char* name) {
		const char* value = g_getenv (name);
		return std::string (value ? value : "");
	};
	const fs::path dll = path_text (env ("ARDOUR_DLL_PATH"));
	const fs::path helper = dll / "dawlab-scan-windows";
	std::error_code ec;
	const auto resolved = fs::weakly_canonical (helper, ec);
	check (!ec, "Не удалось определить путь установки DAW Lab.");
	const auto root = resolved.parent_path ().parent_path ().parent_path ();
	const auto home = path_text (env ("HOME"));
	auto xdg = env ("DAWLAB_WINDOWS_DATA_HOME");
	if (xdg.empty ()) xdg = env ("XDG_DATA_HOME");
	const fs::path data = path_text (xdg.empty () ? (fs::path (home) / ".local/share").string () : xdg);
	if (installed) {
		check (installed->root == root.string () && installed->data == data.string (),
		       "Установка DAW Lab или каталог данных изменились. Откройте поиск из настроек плагинов.");
		return {helper.string (), path_text (installed->root), data.string (), home,
		        path_text (installed->wine), path_text (installed->prefix), true, true, env ("XDG_CONFIG_HOME"), {}, {}};
	}
	PluginPolicy policy;
	const bool global = key.first.empty () && key.second.empty ();
	check ((global || PluginPolicy::validate (key) == PluginPolicy::Result::Ok) &&
	       policy.load () == PluginPolicy::Result::Ok, "Не удалось прочитать сохранённые настройки плагинов.");
	const auto settings = global ? policy.defaults () : policy.effective (key);
	const auto wine = settings.wine.empty () ? (root / "runtime/wine/bin/wine").string () : settings.wine;
	const auto prefix = settings.prefix.empty () ? (data / "dawlab9/windows/default/pfx").string () : settings.prefix;
	return {helper.string (), path_text (root.string ()), data.string (), home, path_text (wine), path_text (prefix),
	        !settings.wine.empty (), !settings.prefix.empty (), env ("XDG_CONFIG_HOME"), {}, {}};
}

struct Report {
	std::string status, details, vst2, vst3;
	bool allow_sync = false;
	bool can_register = false;
	std::string launch_command, digest;
};

std::string
message_text (Json const& field)
{
	auto text = field.get<std::string> ();
	check (!text.empty () && g_utf8_validate (text.data (), text.size (), nullptr));
	return text;
}

Report
interpret (Plan const& plan, bool sync, int code, std::string const& bytes)
{
	check (!bytes.empty () && bytes.find ('\0') == std::string::npos, "Нет читаемого ответа от dawlab-scan-windows.");
	const auto doc = Json::parse (bytes, nullptr, false);
	check (doc.is_object () && doc.at ("schema").is_number_unsigned () && doc.at ("schema") == 1);
	const bool ok = doc.at ("ok").get<bool> ();
	if (!plan.startup.empty ()) {
		check (code == (ok ? 0 : 1) && doc.at ("root") == plan.root && doc.at ("action") == plan.startup);
		Report reply;
		if (!ok) {
			reply.status = "Проверьте сохранённый профиль запуска.";
			reply.details = message_text (doc.at ("error"));
			return reply;
		}
		bool const enabled = doc.at ("remembered").get<bool> ();
		check (doc.at ("valid") == enabled);
		if (plan.startup == "forget") check (!enabled);
		if (plan.startup == "remember") {
			check (enabled && doc.at ("sha256") == plan.digest && doc.at ("wine") == plan.wine &&
			       doc.at ("prefix") == plan.prefix);
		}
		reply.status = enabled ? "При следующем открытии start.sh будет использован сохранённый профиль." :
		                         "Обычный запуск без выбора префикса. Обёртки и настройки поиска сохранены.";
		if (enabled) {
			reply.details = "Сохранённый Wine / Proton\n" + path_text (doc.at ("wine").get<std::string> ()) +
			                "\n\nПрефикс\n" + path_text (doc.at ("prefix").get<std::string> ()) +
			                "\n\nРевизия\n" + path_text (doc.at ("profile").get<std::string> ()) +
			                "\n\nОткройте start.sh без аргументов. Обёртки yabridge используют один префикс на весь процесс.";
		}
		if (doc.contains ("warning")) reply.details += "\n" + message_text (doc.at ("warning"));
		return reply;
	}
	check (code == (ok ? 0 : 1) && doc.at ("activated") == (ok && sync));
	Report result;
	if (!ok) {
		result.status = sync ? "Ошибка синхронизации. Обновите просмотр." : "Ошибка просмотра.";
		result.details = message_text (doc.at ("error")) + "\n\n";
		if (!doc.contains ("candidates")) return result;
	}
	check (doc.at ("dry_run") == !sync && doc.at ("root") == plan.root &&
	       doc.at ("prefix") == plan.prefix && doc.at ("wine") == plan.wine,
	       "Ответ относится к другим настройкам. Откройте окно заново.");
	check (doc.at ("candidates").is_number_unsigned () && doc.at ("plugins").is_number_unsigned ());
	const auto count = doc.at ("candidates").get<uint64_t> ();
	const auto active = doc.at ("plugins").get<uint64_t> ();
	check (active <= count && (!sync || !ok || (active > 0 && active == count)));
	result.details += "Найдено кандидатов — " + std::to_string (count) +
	                  "\nВ активной ревизии — " + std::to_string (active) + "\n";
	const auto& scan = doc.at ("scan");
	check (scan.is_object () && scan.size () <= 2 && scan.size () <= active);
	if (active) {
		const auto profile = path_text (doc.at ("profile").get<std::string> ());
		check (profile.find ((fs::path (plan.data) / "dawlab9/windows/scan/").string ()) == 0);
		result.details += "\nАктивная ревизия\n" + profile + "\n";
		for (auto const& entry : scan.items ()) {
			const bool vst2 = entry.key () == "vst2";
			check (vst2 || entry.key () == "vst3");
			auto& path = vst2 ? result.vst2 : result.vst3;
			path = path_text (entry.value ().get<std::string> ());
			check (path == profile + (vst2 ? "/home/.vst/yabridge" : "/home/.vst3/yabridge"));
			result.details += (vst2 ? "\nСканирование VST2\n" : "\nСканирование VST3\n") + path + "\n";
		}
		check (!scan.empty ());
	} else {
		check (scan.empty () && doc.at ("profile").is_null ());
	}
	bool source = false;
	for (auto kind : {"vst2", "vst3"}) {
		const auto& paths = doc.at ("sources").at (kind);
		check (paths.is_array () && (!scan.contains (kind) || !paths.empty ()));
		if (ok && sync) check (scan.contains (kind) == !paths.empty ());
		if (!paths.empty ()) {
			source = true;
			result.details += std::string (kind) == "vst2" ? "\nИсточники VST2\n" : "\nИсточники VST3\n";
		}
		for (auto const& value : paths) {
			auto path = path_text (value.get<std::string> ());
			check (path.find (plan.prefix + "/drive_c/") == 0);
			result.details += path + "\n";
		}
	}
	check (source == (count != 0));
	if (ok) {
		result.status = sync ? "Новая ревизия активна. Пути готовы для сканирования." :
		                count ? "Просмотр завершён без записи." : "В стандартных каталогах нет VST2 или VST3.";
	}
	if (doc.contains ("warning")) result.details += "\n" + message_text (doc.at ("warning"));
	// A stale current.json is reported as a failed preview with valid
	// discovery data. A new explicit sync is the supported recovery.
	result.allow_sync = !sync && count > 0;
	if (result.allow_sync) {
		result.details += "\nСинхронизация заново проверит эти каталоги и создаст обёртки "
		                  "в отдельном профиле. Список кандидатов может измениться.";
	}
	if (ok && active && active == count && doc.contains ("sha256")) {
		auto sha = doc.at ("sha256").get<std::string> ();
		check (sha.size () == 64 && sha.find_first_not_of ("0123456789abcdef") == std::string::npos);
		result.can_register = true;
		result.digest = sha;
		// Copy only on request. The launcher checks the pinned revision
		// once more before exec. A new process owns its Wine environment.
		Strings args {(fs::path (plan.root) / "lib/ardour9/dawlab-launch-windows").string (),
		              "--wine", plan.wine, "--prefix", plan.prefix, "--launch", "--confirm-sha256", sha};
		for (auto const& arg : args) {
			auto* quoted = g_shell_quote (arg.c_str ());
			if (!result.launch_command.empty ()) result.launch_command += ' ';
			result.launch_command += quoted;
			g_free (quoted);
		}
		result.details += "\nДля загрузки плагинов запомните профиль и перезапустите DAW Lab через start.sh либо выполните скопированную команду. "
		                  "Все обёртки yabridge в этом процессе будут использовать выбранный префикс.";
	}
	return result;
}

std::vector<char*>
argv_for (Strings& values)
{
	std::vector<char*> argv;
	for (auto& s : values) argv.push_back (s.data ());
	argv.push_back (nullptr);
	return argv;
}

pid_t
spawn (Strings args, Strings environment, int output)
{
	const auto& helper = args.front ();
	struct stat info;
	check (!lstat (helper.c_str (), &info) && S_ISREG (info.st_mode) &&
	       (info.st_uid == 0 || info.st_uid == getuid ()) &&
	       !(info.st_mode & (S_ISUID | S_ISGID | 0022)) && !access (helper.c_str (), X_OK),
	       ("Проверьте установку и права " + helper).c_str ());
	auto argv = argv_for (args);
	auto env = argv_for (environment);
	posix_spawn_file_actions_t actions;
	posix_spawnattr_t attr;
	check (!posix_spawn_file_actions_init (&actions), "Не удалось подготовить каналы сканера.");
	int err = posix_spawnattr_init (&attr);
	pid_t child = -1;
	if (!err) {
		err = posix_spawnattr_setflags (&attr, POSIX_SPAWN_SETPGROUP);
		if (!err) err = posix_spawnattr_setpgroup (&attr, 0);
		if (!err) err = output < 0 ? posix_spawn_file_actions_addopen (&actions, STDOUT_FILENO, "/dev/null", O_WRONLY, 0)
		                           : posix_spawn_file_actions_adddup2 (&actions, output, STDOUT_FILENO);
		if (!err) err = posix_spawn_file_actions_addopen (&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0);
		if (!err) err = posix_spawn_file_actions_addopen (&actions, STDERR_FILENO, "/dev/null", O_WRONLY, 0);
#ifdef __GLIBC__
#if __GLIBC_PREREQ(2, 34)
		if (!err) err = posix_spawn_file_actions_addclosefrom_np (&actions, 3);
#endif
#endif
		if (!err) err = posix_spawn (&child, argv.front (), &actions, &attr, argv.data (), env.data ());
		posix_spawnattr_destroy (&attr);
	}
	posix_spawn_file_actions_destroy (&actions);
	if (err) throw std::runtime_error (std::string ("Не удалось запустить сканер. ") + g_strerror (err));
	return child;
}

struct Process {
	int pipefd[2] {-1, -1};
	pid_t pid = -1;

	~Process ()
	{
		for (int fd : pipefd) if (fd >= 0) close (fd);
		if (pid > 0) {
			// A sync may be waiting for dawlab-windows-vst or yabridgectl.
			kill (-pid, SIGKILL);
			while (waitpid (pid, nullptr, 0) < 0 && errno == EINTR) {}
		}
	}
};

std::pair<int, std::string>
capture (Strings args, Strings environment, GCancellable* cancel, gint64 timeout_ms, size_t limit)
{
	const auto deadline = g_get_monotonic_time () + timeout_ms * 1000;
	Process process;
	check (!pipe2 (process.pipefd, O_CLOEXEC), "Не удалось открыть канал сканера.");
	check (!g_cancellable_is_cancelled (cancel), "Операция отменена.");
	process.pid = spawn (std::move (args), std::move (environment), process.pipefd[1]);
	close (process.pipefd[1]);
	process.pipefd[1] = -1;
	std::string bytes;
	pollfd input {process.pipefd[0], POLLIN, 0};
	while (true) {
		check (!g_cancellable_is_cancelled (cancel), "Операция отменена.");
		check (g_get_monotonic_time () < deadline, "Время ожидания истекло. Повторите просмотр.");
		const int ready = poll (&input, 1, 50);
		if (ready < 0 && errno == EINTR) continue;
		check (ready >= 0, "Ошибка ожидания ответа.");
		if (ready) {
			char buf[8192];
			const ssize_t size = read (input.fd, buf, sizeof (buf));
			if (size < 0 && errno == EINTR) continue;
			check (size >= 0, "Ошибка чтения ответа.");
			if (size) {
				bytes.append (buf, size);
				check (bytes.size () <= limit, "Ответ сканера слишком большой.");
				continue;
			}
			input.fd = -1;
		}
		if (input.fd >= 0) continue;
		int status;
		const pid_t done = waitpid (process.pid, &status, WNOHANG);
		if (!done || (done < 0 && errno == EINTR)) continue;
		process.pid = -1;
		check (done > 0 && WIFEXITED (status), "Сканер завершился аварийно. Повторите просмотр.");
		return {WEXITSTATUS (status), std::move (bytes)};
	}
}

Report
run (Plan const& plan, bool sync, GCancellable* cancel, gint64 timeout_ms)
{
	Strings environment {"HOME=" + plan.home, "XDG_DATA_HOME=" + plan.data, "PATH=/usr/bin:/bin", "LC_ALL=C.UTF-8"};
	if (!plan.startup.empty () && !plan.config.empty ()) environment.push_back ("XDG_CONFIG_HOME=" + plan.config);
	auto result = capture (plan.command (sync), std::move (environment), cancel, timeout_ms, 256 * 1024);
	return interpret (plan, sync, result.first, result.second);
}


// dawlab-pair-windows is read-only without --launch. Pin exactly the pair
// displayed by the last successful preview. Never alter plugin preferences,
// register paths, rescan, or select a future startup revision from here.
struct PairTarget {
	std::string root, home, data, cache, wine, first, second;

	Strings command (const std::string& digest) const
	{
		Strings args {root + "/lib/ardour9/dawlab-pair-windows", "--wine", wine, "--prefix", first, "--prefix", second};
		if (!digest.empty ()) args.insert (args.end (), {"--launch", "--confirm-sha256", digest});
		return args;
	}

	bool same (const PairTarget& other) const
	{
		return command ({}) == other.command ({}) && home == other.home && data == other.data && cache == other.cache;
	}
};

PairTarget
pair_defaults ()
{
	const auto* active = g_getenv ("DAWLAB_WINDOWS_DATA_HOME");
	check (!active || !*active, "Уже активен профиль Windows VST. Откройте DAW Lab без него для выбора двух префиксов.");
	const auto plan = load_plan ({});
	check (fs::path (plan.wine).filename () != "proton", "Для двух префиксов выберите Wine вместо Proton в общих настройках и сохраните их.");
	const auto* cache = g_getenv ("XDG_CACHE_HOME");
	return {plan.root, plan.home, plan.data, path_text (cache && *cache ? cache : plan.home + "/.cache"),
	        plan.wine, plan.prefix, {}};
}

struct PairReport {
	std::string status, details, digest;
};

PairReport
pair_report (const PairTarget& selected, int code, const std::string& bytes)
{
	auto valid = [] (bool ok) { check (ok, "Неверный ответ dawlab-pair-windows. Повторите просмотр."); };
	auto digest = [&] (const Json& value) {
		const auto sha = message_text (value);
		valid (sha.size () == 64 && sha.find_first_not_of ("0123456789abcdef") == std::string::npos);
		return sha;
	};
	const auto doc = Json::parse (bytes, nullptr, false);
	valid (doc.is_object () && !bytes.empty () && bytes.find ('\0') == std::string::npos);
	if (code == 1 && doc.at ("ok") == false) return {"Пара пока недоступна", message_text (doc.at ("error")), {}};
	valid (code == 0 && doc.at ("ok") == true && doc.at ("dry_run") == true && doc.at ("schema").is_number_unsigned () &&
	       doc.at ("schema") == 1 && doc.at ("root") == selected.root && doc.at ("mode") == "paired-vst2");
	const auto& profiles = doc.at ("profiles");
	valid (profiles.is_array () && profiles.size () == 2);
	std::set<uint64_t> ids;
	unsigned count = 0;
	const auto& runtime = doc.at ("runtime");
	valid (runtime.is_object () && !runtime.contains ("WINEPREFIX"));
	std::string details = "Загрузчик Wine\n" + path_text (message_text (runtime.at ("WINELOADER"))) + "\n\n";
	for (size_t i = 0; i < 2; ++i) {
		const auto& profile = profiles.at (i);
		const auto& prefix = i ? selected.second : selected.first;
		valid (profile.at ("prefix") == prefix);
		const auto& modules = profile.at ("modules");
		valid (modules.is_array () && !modules.empty ());
		details += "Префикс " + std::to_string (i + 1) + " — " + prefix + "\nРевизия " + digest (profile.at ("revision")) + "\n";
		for (const auto& module : modules) {
			const auto path = path_text (message_text (module.at ("dll")));
			valid (path.find (prefix + "/drive_c/") == 0 && !g_ascii_strcasecmp (fs::path (path).extension ().c_str (), ".dll"));
			const auto& keys = module.at ("ids");
			valid (keys.is_array () && !keys.empty ());
			details += "\n" + path + "\nVST2 ID";
			for (const auto& item : keys) {
				valid (item.is_number_unsigned ());
				const auto id = item.get<uint64_t> ();
				valid (id && id <= UINT32_MAX && ids.insert (id).second);
				details += "  " + std::to_string (id);
			}
			details += "\n";
			++count;
		}
		details += "\n";
	}
	const auto sha = digest (doc.at ("sha256"));
	details += "SHA-256 пары\n" + sha;
	return {"Проверено модулей VST2 — " + std::to_string (count) + ". Уникальных ID — " + std::to_string (ids.size ()) + ".",
	        std::move (details), sha};
}

struct PairController : std::enable_shared_from_this<PairController> {
	PairTarget selected = pair_defaults ();
	PairReport report;
	GCancellable* pending = nullptr;
	std::function<void ()> render;
	bool closed = false;
	GPid launched = -1;

	~PairController () { close (); }

	void close ()
	{
		closed = true;
		render = {};
		if (pending) {
			g_cancellable_cancel (pending);
			g_clear_object (&pending);
		}
	}

	void reset (std::string status)
	{
		launched = -1;
		report = {std::move (status), {}, {}};
		if (render) render ();
	}

	void choose (std::string first, std::string second)
	{
		if (closed || pending) return;
		selected.first = std::move (first);
		selected.second = std::move (second);
		reset ("Выберите две папки префиксов и нажмите «Просмотр».");
	}

	struct Job {
		std::weak_ptr<PairController> owner;
		PairTarget selected;
		Strings env;
		std::string digest;
		PairReport report;
		GPid child = -1;
	};

	static void worker (GTask* task, gpointer, gpointer data, GCancellable* cancel)
	{
		auto& job = *static_cast<Job*> (data);
		try {
			const auto args = job.selected.command (job.digest);
			if (job.digest.empty ()) {
				auto output = capture (args, std::move (job.env), cancel, 135000, 4 * 1024 * 1024);
				job.report = pair_report (job.selected, output.first, output.second);
			} else {
				// This child can exec Studio. Never put it in the preview's
				// cancellation group or tie its lifetime to this dialog.
				job.child = spawn (args, std::move (job.env), -1);
				job.report.status = "Запрос передан. Перед открытием новой копии DAW Lab ещё раз проверит пару.";
			}
		} catch (Json::exception const&) {
			job.report.status = "Проверьте версию dawlab-pair-windows.";
		} catch (std::exception const& error) {
			job.report.status = error.what ();
		}
		g_task_return_boolean (task, true);
	}

	static void finished (GObject*, GAsyncResult* result, gpointer)
	{
		auto* task = G_TASK (result);
		auto& job = *static_cast<Job*> (g_task_get_task_data (task));
		if (job.child > 0) {
			using Weak = std::weak_ptr<PairController>;
			g_child_watch_add_full (G_PRIORITY_DEFAULT, job.child, [] (GPid pid, gint status, gpointer ptr) {
				g_spawn_close_pid (pid);
				auto owner = static_cast<Weak*> (ptr)->lock ();
				if (owner && !owner->closed && owner->launched == pid)
					owner->reset (WIFEXITED (status) && !WEXITSTATUS (status) ? "Отдельный экземпляр завершил работу." :
					              "Не удалось запустить пару или новый экземпляр завершился с ошибкой. Обновите просмотр.");
			}, new Weak (job.owner), [] (gpointer p) { delete static_cast<Weak*> (p); });
		}
		auto owner = job.owner.lock ();
		if (!owner || owner->pending != g_task_get_cancellable (task)) return;
		g_clear_object (&owner->pending);
		owner->launched = job.child;
		owner->report = std::move (job.report);
		if (owner->render) owner->render ();
	}

	bool begin (std::string confirmed = {})
	{
		if (closed || pending || (!confirmed.empty () && confirmed != report.digest)) return false;
		try {
			auto fresh = pair_defaults ();
			fresh.first = path_text (selected.first);
			fresh.second = path_text (selected.second);
			check (fresh.same (selected), "Настройки Wine или каталоги данных изменились. Откройте окно заново.");
			check (fresh.first != fresh.second && fresh.first != "/" && fresh.second != "/" &&
			       fresh.first.find (fresh.second + "/") != 0 && fresh.second.find (fresh.first + "/") != 0,
			       "Нужны два отдельных, невложенных префикса.");
		} catch (std::exception const& error) {
			reset (error.what ());
			return false;
		}
		Strings env;
		if (confirmed.empty ()) {
			env = {"HOME=" + selected.home, "XDG_DATA_HOME=" + selected.data, "XDG_CACHE_HOME=" + selected.cache,
			       "LC_ALL=C.UTF-8", "PATH=/usr/bin:/bin"};
		} else {
			// The installed launcher constructs Studio's GUI/audio environment.
			auto** parent = g_get_environ ();
			for (auto** item = parent; *item; ++item) env.emplace_back (*item);
			g_strfreev (parent);
		}
		pending = g_cancellable_new ();
		auto* task = g_task_new (nullptr, pending, finished, nullptr);
		reset (confirmed.empty () ? "Проверяем профили и кэш VST2…" : "Передаём подтверждённую пару…");
		auto* job = new Job {weak_from_this (), selected, std::move (env), std::move (confirmed), {}};
		g_task_set_task_data (task, job, [] (gpointer p) { delete static_cast<Job*> (p); });
		g_task_run_in_thread (task, worker);
		g_object_unref (task);
		return true;
	}
};

// Only the main context accesses the controller. A job keeps a snapshot
// and a weak reference, never a GTK widget or a pointer to a dialog.
struct Controller : std::enable_shared_from_this<Controller> {
	PluginPolicy::Key key;
	const std::optional<InstalledWindowsProfile> installed;
	Plan plan;
	Report report;
	std::function<void ()> render;
	GCancellable* pending = nullptr;
	bool closed = false;

	explicit Controller (PluginPolicy::Key k, std::optional<InstalledWindowsProfile> selection = {})
		: key (std::move (k)), installed (std::move (selection)), plan (load_plan (key, installed))
	{
		report.status = installed ? "Проверьте пути установки. Для поиска файлов нажмите «Просмотр»." :
		                            "Проверьте сохранённые пути и нажмите «Просмотр».";
	}

	~Controller () { close (); }

	void close ()
	{
		closed = true;
		render = {};
		if (pending) {
			g_cancellable_cancel (pending);
			g_clear_object (&pending);
		}
	}

	struct Job {
		std::weak_ptr<Controller> owner;
		Plan plan;
		bool sync;
		gint64 timeout;
		Report result;
	};

	static void worker (GTask* task, gpointer, gpointer data, GCancellable* cancel)
	{
		auto& job = *static_cast<Job*> (data);
		try {
			job.result = run (job.plan, job.sync, cancel, job.timeout);
		} catch (Json::exception const&) {
			job.result.status = "Неверные поля JSON. Проверьте версию сканера.";
		} catch (std::exception const& error) {
			job.result.status = error.what ();
		}
		g_task_return_boolean (task, true);
	}

	static void finished (GObject*, GAsyncResult* async, gpointer)
	{
		auto* task = G_TASK (async);
		auto& job = *static_cast<Job*> (g_task_get_task_data (task));
		auto owner = job.owner.lock ();
		if (!owner || owner->pending != g_task_get_cancellable (task)) return;
		g_clear_object (&owner->pending);
		owner->report = std::move (job.result);
		if (owner->render) owner->render ();
	}

	bool begin (bool sync, gint64 timeout_ms = 0, std::string startup = {})
	{
		if (closed || pending || (sync && !report.allow_sync)) return false;
		if (!startup.empty () && (sync || (startup != "status" && startup != "forget" &&
		                            (startup != "remember" || !report.can_register || report.digest.empty ())))) return false;
		const auto digest = report.digest;
		report = {};
		try {
			const auto fresh = load_plan (key, installed);
			if (plan.command (false) != fresh.command (false) || plan.wine != fresh.wine ||
			    plan.prefix != fresh.prefix || plan.data != fresh.data || plan.home != fresh.home ||
			    plan.root != fresh.root || plan.config != fresh.config) {
				plan = fresh;
				report.status = "Настройки изменились. Проверьте пути и повторите просмотр.";
				if (render) render ();
				return false;
			}
		} catch (std::exception const& error) {
			report.status = error.what ();
			if (render) render ();
			return false;
		}
		report.status = sync ? "Создаётся новая ревизия…" : "Идёт поиск кандидатов…";
		report.details = "При закрытии окна сканер будет остановлен. Уже активированная ревизия сохранится.";
		Plan request = plan;
		if (!startup.empty ()) {
			request.helper = (fs::path (plan.root) / "lib/ardour9/dawlab-remember-windows").string ();
			request.startup = startup;
			request.digest = digest;
			if (!timeout_ms) timeout_ms = 85000;
			report.status = "Проверка настроек запуска…";
			report.details = "Изменение применяется при следующем запуске без аргументов.";
		}
		pending = g_cancellable_new ();
		auto* task = g_task_new (nullptr, pending, finished, nullptr);
		auto* job = new Job {weak_from_this (), std::move (request), sync, timeout_ms ? timeout_ms : (sync ? 630000 : 30000), {}};
		g_task_set_task_data (task, job, [] (gpointer p) { delete static_cast<Job*> (p); });
		g_task_run_in_thread (task, worker);
		g_object_unref (task);
		if (render) render ();
		return true;
	}
};
} // namespace

#ifndef DAWLAB_TEST_SCAN_DIALOG
static void
scan_dialog (Gtk::Window& parent, PluginPolicy::Key const& key, const std::optional<InstalledWindowsProfile>& installed)
{
	using namespace Gtk;
	std::shared_ptr<Controller> controller;
	try {
		controller = std::make_shared<Controller> (key, installed);
	} catch (std::exception const& e) {
		MessageDialog message (parent, e.what (), false, MESSAGE_ERROR, BUTTONS_OK, true);
		message.run ();
		return;
	}

	Dialog dialog ("Профиль Windows VST", parent, true);
	dialog.property_destroy_with_parent () = true;
	dialog.set_default_size (720, 510);
	auto* box = dialog.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (10);
	Label scope (installed ? "Окружение установщика. Сохранённые настройки плагинов не меняются." :
	             key.first.empty () ? "Общие настройки плагинов" : "Сохранённые настройки выбранного плагина",
	             ALIGN_LEFT, ALIGN_CENTER);
	Label status;
	status.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
	status.set_line_wrap (true);
	status.set_max_width_chars (78);
	box->pack_start (scope, PACK_SHRINK);
	box->pack_start (status, PACK_SHRINK);
	ScrolledWindow scroll;
	scroll.set_policy (POLICY_NEVER, POLICY_AUTOMATIC);
	TextView text;
	text.set_editable (false);
	text.set_wrap_mode (WRAP_CHAR);
	text.set_left_margin (8);
	text.set_right_margin (8);
	scroll.add (text);
	box->pack_start (scroll);
	HBox copies (false, 8);
	Button copy2 ("Копировать путь VST2"), copy3 ("Копировать путь VST3");
	copies.pack_start (copy2, PACK_SHRINK);
	copies.pack_start (copy3, PACK_SHRINK);
	Button launch ("Копировать команду запуска");
	launch.set_tooltip_text ("Запуск DAW Lab с этим Wine и префиксом. Команда действует до смены ревизии.");
	copies.pack_start (launch, PACK_SHRINK);
	box->pack_start (copies, PACK_SHRINK);
	Label change ("Новая ревизия заменит активную. Прежние обёртки и исходные плагины сохранятся.",
	              ALIGN_LEFT, ALIGN_CENTER);
	change.set_line_wrap (true);
	change.set_max_width_chars (78);
	box->pack_start (change, PACK_SHRINK);
	HBox actions (false, 8);
	Button preview ("Просмотр"), sync ("Создать и активировать ревизию");
	preview.set_tooltip_text ("Только поиск кандидатов и проверка текущей ревизии без записи.");
	actions.pack_start (preview, PACK_SHRINK);
	actions.pack_start (sync, PACK_SHRINK);
	Button add_paths ("Добавить в поиск Ardour…");
	actions.pack_start (add_paths, PACK_SHRINK);
	box->pack_start (actions, PACK_SHRINK);
	HBox startup (false, 8);
	Button remember ("Запомнить для запуска"), status_btn ("Проверить запуск"), forget ("Забыть профиль запуска");
	remember.set_tooltip_text ("Применять эту ревизию при открытии start.sh без аргументов.");
	forget.set_tooltip_text ("Удалить только выбор профиля при запуске этой установки DAW Lab.");
	startup.pack_start (remember, PACK_SHRINK);
	startup.pack_start (status_btn, PACK_SHRINK);
	startup.pack_start (forget, PACK_SHRINK);
	box->pack_start (startup, PACK_SHRINK);
	box->reorder_child (startup, 3);
	dialog.add_button ("Закрыть", RESPONSE_CLOSE);
	dialog.set_default_response (RESPONSE_CLOSE);

	controller->render = [&] {
		const auto& result = controller->report;
		status.set_text (result.status);
		text.get_buffer ()->set_text (controller->plan.description () + "\n\n" + result.details);
		scroll.get_vadjustment ()->set_value (0);
		preview.set_sensitive (!controller->pending);
		preview.set_label (result.allow_sync ? "Обновить просмотр" : "Просмотр");
		sync.set_sensitive (!controller->pending && result.allow_sync);
		copy2.set_sensitive (!result.vst2.empty ());
		copy3.set_sensitive (!result.vst3.empty ());
		add_paths.set_sensitive (!controller->pending && result.can_register);
		remember.set_sensitive (!controller->pending && result.can_register);
		status_btn.set_sensitive (!controller->pending);
		forget.set_sensitive (!controller->pending);
		launch.set_sensitive (!controller->pending && !result.launch_command.empty ());
	};
	copy2.signal_clicked ().connect ([&] { Clipboard::get ()->set_text (controller->report.vst2); });
	copy3.signal_clicked ().connect ([&] { Clipboard::get ()->set_text (controller->report.vst3); });
	launch.signal_clicked ().connect ([&] {
		if (!controller->pending && !controller->report.launch_command.empty ())
			Clipboard::get ()->set_text (controller->report.launch_command);
	});
	add_paths.signal_clicked ().connect ([&] {
		const auto& p = controller->plan;
		const auto& r = controller->report;
		if (!controller->pending && r.can_register)
			show_scan_paths (dialog, {p.root, p.prefix, p.wine, r.vst2, r.vst3});
	});
	remember.signal_clicked ().connect ([&] { controller->begin (false, 0, "remember"); });
	status_btn.signal_clicked ().connect ([&] { controller->begin (false, 0, "status"); });
	forget.signal_clicked ().connect ([&] { controller->begin (false, 0, "forget"); });
	preview.signal_clicked ().connect ([&] { controller->begin (false); });
	sync.signal_clicked ().connect ([&] { controller->begin (true); });
	dialog.signal_hide ().connect ([&] { controller->close (); });
	controller->render ();
	dialog.show_all_children ();
	preview.grab_focus ();
	dialog.run ();
	controller->close ();
}

void
show_scan_windows (Gtk::Window& parent, std::string const& format, std::string const& id)
{
	scan_dialog (parent, {format, id}, {});
}

void
show_installed_windows (Gtk::Window& parent, InstalledWindowsProfile const& installed)
{
	scan_dialog (parent, {}, installed);
}

void
show_pair_windows (Gtk::Window& parent)
{
	using namespace Gtk;
	std::shared_ptr<PairController> ui;
	try {
		ui = std::make_shared<PairController> ();
	} catch (const std::exception& e) {
		MessageDialog message (parent, e.what (), false, MESSAGE_INFO, BUTTONS_OK, true);
		message.run ();
		return;
	}

	Dialog dialog ("Два префикса Windows VST2", parent, true);
	dialog.property_destroy_with_parent () = true;
	dialog.set_default_size (720, 530);
	auto* box = dialog.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (8);
	Label note ("Только VST2. Заранее откройте оба профиля по отдельности и обновите кэш плагинов. "
	            "Просмотр сверяет готовые ревизии без загрузки DLL.", ALIGN_LEFT, ALIGN_CENTER);
	note.set_line_wrap (true);
	note.set_width_chars (72);
	box->pack_start (note, PACK_SHRINK);
	Label wine ("Общий Wine — " + ui->selected.wine, ALIGN_LEFT, ALIGN_CENTER);
	wine.set_ellipsize (Pango::ELLIPSIZE_MIDDLE);
	wine.set_tooltip_text (ui->selected.wine);
	box->pack_start (wine, PACK_SHRINK);
	Entry first, second;
	first.set_text (ui->selected.first);
	auto row = [&] (Entry& path, const char* title) {
		auto* line = manage (new HBox (false, 8));
		line->pack_start (*manage (new Label (title)), PACK_SHRINK);
		line->pack_start (path);
		auto* select = manage (new Button ("Выбрать…"));
		line->pack_end (*select, PACK_SHRINK);
		box->pack_start (*line, PACK_SHRINK);
		select->signal_clicked ().connect ([&, title, entry = &path] {
			FileChooserDialog picker (dialog, title, FILE_CHOOSER_ACTION_SELECT_FOLDER);
			picker.set_local_only (true);
			picker.set_create_folders (false);
			picker.add_button ("Отмена", RESPONSE_CANCEL);
			picker.add_button ("Выбрать", RESPONSE_ACCEPT);
			if (picker.run () == RESPONSE_ACCEPT) entry->set_text (picker.get_filename ());
		});
		path.signal_changed ().connect ([&] { ui->choose (first.get_text (), second.get_text ()); });
		return line;
	};
	auto* row1 = row (first, "Префикс 1");
	auto* row2 = row (second, "Префикс 2");
	Label status;
	status.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
	status.set_line_wrap (true);
	status.set_max_width_chars (76);
	box->pack_start (status, PACK_SHRINK);
	ScrolledWindow scroll;
	scroll.set_policy (POLICY_NEVER, POLICY_AUTOMATIC);
	TextView details;
	details.set_editable (false);
	details.set_wrap_mode (WRAP_CHAR);
	details.set_left_margin (8);
	details.set_right_margin (8);
	scroll.add (details);
	box->pack_start (scroll);
	HBox actions (false, 8);
	Button preview ("Просмотр"), launch ("Открыть новый экземпляр…");
	actions.pack_start (preview, PACK_SHRINK);
	actions.pack_start (launch, PACK_SHRINK);
	box->pack_start (actions, PACK_SHRINK);
	dialog.add_button ("Закрыть", RESPONSE_CLOSE);
	dialog.set_default_response (RESPONSE_CLOSE);
	ui->render = [&] {
		status.set_text (ui->report.status);
		details.get_buffer ()->set_text (ui->report.details);
		scroll.get_vadjustment ()->set_value (0);
		row1->set_sensitive (!ui->pending);
		row2->set_sensitive (!ui->pending);
		preview.set_sensitive (!ui->pending && !ui->selected.first.empty () && !ui->selected.second.empty ());
		launch.set_sensitive (!ui->pending && !ui->report.digest.empty ());
	};
	preview.signal_clicked ().connect ([&] { ui->begin (); });
	launch.signal_clicked ().connect ([&] {
		const auto sha = ui->report.digest;
		if (sha.empty () || ui->pending) return;
		MessageDialog confirm (dialog, "Открыть новый экземпляр DAW Lab?", false, MESSAGE_WARNING, BUTTONS_NONE, true);
		confirm.set_title ("Разовый запуск Windows VST2");
		confirm.set_secondary_text ("Продолжайте, только если доверяете всем DLL из списка. Новый экземпляр сможет загрузить эти плагины. "
		                            "Текущий сеанс и сохранённый профиль запуска останутся без изменений.", false);
		auto* cancel = confirm.add_button ("Отмена", RESPONSE_CANCEL);
		confirm.add_button ("Открыть один раз", RESPONSE_ACCEPT);
		confirm.set_default_response (RESPONSE_CANCEL);
		cancel->grab_focus ();
		if (confirm.run () == RESPONSE_ACCEPT) ui->begin (sha);
	});
	dialog.signal_hide ().connect ([&] { ui->close (); });
	ui->choose (first.get_text (), second.get_text ());
	dialog.show_all_children ();
	second.grab_focus ();
	dialog.run ();
	ui->close ();
}
#endif

} // namespace DAWLab
