// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_installer.h"
#include "lab_plugin_policy.h"
#include "lab_scan_windows.h"

#include <cerrno>
#include <filesystem>
#include <string>
#include <utility>
#include <vector>

#include <glib.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#ifndef DAWLAB_INSTALLER_TEST
#include <algorithm>
#include <functional>
#include <memory>
#include <stdexcept>
#include <fcntl.h>
#include <spawn.h>

#include <gio/gio.h>
#include <nlohmann/json.hpp>
#include <ytkmm/accelgroup.h>
#include <ytkmm/entry.h>
#include <ytkmm/filechooserdialog.h>
#include <ytkmm/messagedialog.h>
#include <ytkmm/scrolledwindow.h>
#include <ytkmm/table.h>
#include <ytkmm/textview.h>
#endif

namespace DAWLab {
namespace {

struct Paths {
	std::string exe;
	std::string wine;
	std::string prefix;
	bool dxvk = false;
	bool vkd3d = false;
	std::string named = {}; // Explicit, one installation only. Never inferred from a path.
};

using Arguments = std::vector<std::string>;

/* Path text is shown verbatim in the final, non-markup summary. Do not
 * allow extra lines or direction overrides that could disguise a suffix. */
bool
local_path (const std::string& path)
{
	if (path.empty () || path[0] != '/' || path.compare (0, 2, "//") == 0 ||
	    !g_utf8_validate (path.data (), path.size (), nullptr)) return false;
	for (auto* p = path.c_str (); *p; p = g_utf8_next_char (p)) {
		const gunichar ch = g_utf8_get_char (p);
		if (g_unichar_iscntrl (ch) || (ch >= 0x2028 && ch <= 0x202e) || (ch >= 0x2066 && ch <= 0x2069)) return false;
	}
	return true;
}

bool
load_paths (const std::string& format, const std::string& id, Paths& paths)
{
	paths = {};
	PluginPolicy policy;
	const bool global = format.empty () && id.empty ();
	const PluginPolicy::Key key {format, id};
	if ((!global && PluginPolicy::validate (key) != PluginPolicy::Result::Ok) ||
	    policy.load () != PluginPolicy::Result::Ok) return false;
	const auto settings = global ? policy.defaults () : policy.effective (key);
	if ((!settings.wine.empty () && !local_path (settings.wine)) ||
	    (!settings.prefix.empty () && !local_path (settings.prefix))) return false;
	paths.wine = settings.wine;
	paths.prefix = settings.prefix;
	paths.dxvk = settings.dxvk;
	paths.vkd3d = settings.vkd3d;
	return true;
}

bool
exe_name (const std::string& path)
{
	return path.size () >= 4 && g_ascii_strcasecmp (path.c_str () + path.size () - 4, ".exe") == 0;
}

bool
installer_file (const std::string& path, struct stat& info)
{
	return local_path (path) && exe_name (path) && !stat (path.c_str (), &info) &&
	       S_ISREG (info.st_mode) && !access (path.c_str (), R_OK);
}

bool
same_installer (const std::string& path, const struct stat& selected)
{
	struct stat now;
	return installer_file (path, now) && now.st_dev == selected.st_dev && now.st_ino == selected.st_ino &&
	       now.st_size == selected.st_size && now.st_mtim.tv_sec == selected.st_mtim.tv_sec &&
	       now.st_mtim.tv_nsec == selected.st_mtim.tv_nsec && now.st_ctim.tv_sec == selected.st_ctim.tv_sec &&
	       now.st_ctim.tv_nsec == selected.st_ctim.tv_nsec;
}

int
helper_status (const std::string& path)
{
	struct stat info;
	if (stat (path.c_str (), &info)) return errno;
	if (!S_ISREG (info.st_mode) || (info.st_mode & (S_ISUID | S_ISGID | S_IWOTH))) return EACCES;
	return access (path.c_str (), X_OK) ? errno : 0;
}

std::string
helper_path (const std::string& dll_dir)
{
	return dll_dir + (dll_dir.back () == '/' ? "" : "/") + "dawlab-installer";
}

/* Preview the defaults from tools/lab/distribution/installer.py. Keep
 * empty overrides empty in argv so the helper owns their resolution. */
struct Defaults {
	std::string wine;
	std::string prefix;
	std::string root;
	std::string data;
};

Defaults
preview (const std::string& dll_dir, const char* data, const char* home)
{
	namespace fs = std::filesystem;
	std::error_code ec;
	const auto helper = fs::weakly_canonical (helper_path (dll_dir), ec);
	const auto root = helper.parent_path ().parent_path ().parent_path ();
	const auto base = data && *data ? fs::path (data) : fs::path (home ? home : "") / ".local/share";
	Defaults paths;
	if (!ec && local_path (root.string ())) {
		paths.root = root.string ();
		paths.wine = (root / "runtime/wine/bin/wine").string ();
	}
	if (local_path (base.string ())) {
		paths.data = base.string ();
		paths.prefix = (base / "dawlab9/windows/default/pfx").string ();
	}
	return paths;
}

bool
valid_name (const std::string& name)
{
	if (name.empty () || name.size () > 48 * 4 || !g_utf8_validate (name.data (), name.size (), nullptr)) return false;
	unsigned count = 0;
	for (auto* p = name.c_str (); *p; p = g_utf8_next_char (p)) {
		const auto c = g_utf8_get_char (p);
		if (++count > 48 || !(c == '_' || c == '-' || g_unichar_isalpha (c) || g_unichar_isdigit (c))) return false;
	}
	return true;
}

bool
proton (const Paths& paths)
{
	return std::filesystem::path (paths.wine).filename () == "proton";
}

std::string
named_prefix (const Defaults& defaults, const std::string& name)
{
	if (!valid_name (name) || !local_path (defaults.data)) return {};
	return (std::filesystem::path (defaults.data) / "dawlab9/windows/named" / name / "pfx").string ();
}

// Preview only. The backend must repeat its checks and reserve the name
// exclusively after confirmation. A dangling symlink also occupies a name.
bool
available (const std::string& path)
{
	const auto parent = std::filesystem::path (path).parent_path ();
	if (parent.empty () || !parent.is_absolute ()) return false;
	std::filesystem::path current;
	for (const auto& part : parent) {
		if (part == "." || part == "..") return false;
		current /= part;
		struct stat info;
		if (lstat (current.c_str (), &info)) {
			if (errno != ENOENT) return false;
		} else if (!S_ISDIR (info.st_mode) || current == parent) {
			return false;
		}
	}
	return true;
}

// Value only. A long-running installer can outlive preferences, the current
// session or a later edit to either the global or plugin-specific policy.
struct Installation {
	std::string file;
	InstalledWindowsProfile target;

	Installation (const Paths& selected, const Defaults& defaults)
		: file (selected.exe)
		, target {defaults.root, defaults.data, selected.wine.empty () ? defaults.wine : selected.wine,
		          selected.prefix.empty () ? defaults.prefix : selected.prefix}
	{}

	bool succeeded (int status) const { return WIFEXITED (status) && WEXITSTATUS (status) == 0; }
};

bool
valid_choices (const Paths& paths, const std::string& dll_dir)
{
	if (!paths.named.empty ()) {
		if (proton (paths) || !valid_name (paths.named)) return false;
		const auto suffix = "/dawlab9/windows/named/" + paths.named + "/pfx";
		if (paths.prefix.size () < suffix.size () ||
		    paths.prefix.compare (paths.prefix.size () - suffix.size (), suffix.size (), suffix)) return false;
	}
	return local_path (dll_dir) && (paths.exe.empty () || (local_path (paths.exe) && exe_name (paths.exe))) &&
	       (paths.wine.empty () || local_path (paths.wine)) && (paths.prefix.empty () || local_path (paths.prefix));
}

void
append_choices (Arguments& args, const Paths& paths)
{
	if (!paths.exe.empty ()) args.insert (args.end (), {"--exe", paths.exe});
	if (!paths.wine.empty ()) args.insert (args.end (), {"--wine", paths.wine});
	if (!paths.prefix.empty ()) args.insert (args.end (), {"--prefix", paths.prefix});
	if (!paths.named.empty ()) {
		// argparse would mistake a leading '-' for another option.
		if (paths.named.front () == '-') args.push_back ("--prepare-named=" + paths.named);
		else args.insert (args.end (), {"--prepare-named", paths.named});
	} else if (paths.prefix.empty () && !proton (paths)) {
		args.push_back ("--prepare-default");
	} else {
		return;
	}
	if (paths.dxvk) args.push_back ("--dxvk");
	if (paths.vkd3d) args.push_back ("--vkd3d");
}

Arguments
arguments (const Paths& paths, const std::string& dll_dir, bool confirmed)
{
	if (!confirmed || paths.exe.empty () || !valid_choices (paths, dll_dir)) return {};
	Arguments args {helper_path (dll_dir)};
	append_choices (args, paths);
	return args;
}

Arguments
compat_arguments (const Paths& paths, const std::string& dll_dir)
{
	if (!valid_choices (paths, dll_dir)) return {};
	Arguments args {(std::filesystem::path (dll_dir) / "dawlab-compat-check").string ()};
	append_choices (args, paths);
	return args;
}

std::vector<char*>
as_argv (Arguments& args)
{
	std::vector<char*> argv;
	for (auto& arg : args) argv.push_back (arg.data ());
	argv.push_back (nullptr);
	return argv;
}

#ifndef DAWLAB_INSTALLER_TEST

void
error (Gtk::Window& parent, const std::string& text)
{
	Gtk::MessageDialog message (parent, text, false, Gtk::MESSAGE_ERROR, Gtk::BUTTONS_OK, true);
	message.run ();
}

/* No pointer to a preferences window or session survives the click. A
 * helper may finish long after the caller has been destroyed. */
void
report_failure (const std::string& text)
{
	// A modeless alert cannot receive input while launch preferences hold
	// the grab. Resolve the current modal parent only on the GTK thread.
	GtkWidget* grab = gtk_grab_get_current ();
	GtkWidget* top = grab ? gtk_widget_get_toplevel (grab) : nullptr;
	GtkWindow* parent = top && GTK_IS_WINDOW (top) && gtk_window_get_modal (GTK_WINDOW (top)) ? GTK_WINDOW (top) : nullptr;
	const auto flags = parent ? GtkDialogFlags (GTK_DIALOG_MODAL | GTK_DIALOG_DESTROY_WITH_PARENT) : GtkDialogFlags (0);
	auto* dialog = gtk_message_dialog_new (parent, flags, GTK_MESSAGE_ERROR, GTK_BUTTONS_CLOSE,
	                                       "%s", text.c_str ());
	g_signal_connect_swapped (dialog, "response", G_CALLBACK (gtk_widget_destroy), dialog);
	gtk_widget_show (dialog);
}

void
offer_response (GtkDialog* dialog, gint response, gpointer data)
{
	auto* window = GTK_WIDGET (dialog);
	if (!gtk_widget_get_visible (window)) return;
	if (response == GTK_RESPONSE_ACCEPT) {
		const auto target = *static_cast<InstalledWindowsProfile*> (data);
		gtk_widget_hide (window);
		// The existing scan dialog still requires an explicit Preview.
		show_installed_windows (*Glib::wrap (GTK_WINDOW (dialog)), target);
	}
	gtk_widget_destroy (window);
}

void
offer_scan (const Installation& result)
{
	// No nested run() or input grab on child exit. Give the invitation its
	// own group so it remains usable even with modal preferences still open.
	auto* dialog = gtk_dialog_new_with_buttons ("Поиск VST после установки", nullptr, GtkDialogFlags (0),
	                                            "Позже", GTK_RESPONSE_CANCEL, "Открыть поиск VST…", GTK_RESPONSE_ACCEPT, nullptr);
	auto* group = gtk_window_group_new ();
	gtk_window_group_add_window (group, GTK_WINDOW (dialog));
	g_object_unref (group);
	gtk_window_set_focus_on_map (GTK_WINDOW (dialog), false);
	gtk_window_set_default_size (GTK_WINDOW (dialog), 520, -1);
	gtk_dialog_set_default_response (GTK_DIALOG (dialog), GTK_RESPONSE_CANCEL);
	auto* box = gtk_dialog_get_content_area (GTK_DIALOG (dialog));
	gtk_container_set_border_width (GTK_CONTAINER (box), 12);
	gtk_box_set_spacing (GTK_BOX (box), 8);
	auto line = [box] (const std::string& value, bool path = false) {
		auto* label = gtk_label_new (value.c_str ());
		gtk_misc_set_alignment (GTK_MISC (label), 0.f, 0.5f);
		if (path) {
			gtk_label_set_ellipsize (GTK_LABEL (label), PANGO_ELLIPSIZE_MIDDLE);
			gtk_widget_set_tooltip_text (label, value.c_str ());
		} else {
			gtk_label_set_line_wrap (GTK_LABEL (label), true);
			gtk_label_set_width_chars (GTK_LABEL (label), 52);
		}
		gtk_box_pack_start (GTK_BOX (box), label, false, false, 0);
	};
	line ("Установщик завершил работу без ошибок.");
	line (result.file, true);
	line ("Открыть поиск Windows VST в этом префиксе?");
	line (result.target.prefix, true);
	line ("Поиск файлов начнётся только после нажатия «Просмотр». Настройки плагинов не изменятся.");
	g_signal_connect_data (dialog, "response", G_CALLBACK (offer_response), new InstalledWindowsProfile (result.target),
	                       [] (gpointer p, GClosure*) { delete static_cast<InstalledWindowsProfile*> (p); }, GConnectFlags (0));
	gtk_widget_show_all (dialog);
}

void
finished (GPid pid, gint status, gpointer data)
{
	g_spawn_close_pid (pid);
	const auto& result = *static_cast<Installation*> (data);
	if (result.succeeded (status)) {
		offer_scan (result);
		return;
	}
	std::string message = "Не удалось выполнить установку.";
	if (WIFEXITED (status)) message += " Код завершения " + std::to_string (WEXITSTATUS (status)) + ".";
	report_failure (message + "\nПроверьте выбранный Wine / Proton и подготовленный префикс.");
}

struct Launch {
	Arguments   args;
	struct stat selected;
	Installation installation;
	char**      environment = g_get_environ ();
	~Launch () { g_strfreev (environment); }
};

/* Run the filesystem checks and exec handshake outside GTK. posix_spawn
 * takes a single absolute executable path, never a command or PATH search. */
void
spawn_helper (GTask* task, gpointer, gpointer data, GCancellable*)
{
	auto& launch = *static_cast<Launch*> (data);
	auto& args = launch.args;
	if (!same_installer (args[2], launch.selected)) {
		g_task_return_int (task, ESTALE);
		return;
	}
	if (const auto status = helper_status (args.front ())) {
		g_task_return_int (task, status);
		return;
	}
	auto argv = as_argv (args);
	pid_t pid;
	posix_spawn_file_actions_t actions;
	int result = posix_spawn_file_actions_init (&actions);
	if (!result) {
		result = posix_spawn_file_actions_addopen (&actions, STDIN_FILENO, "/dev/null", O_RDONLY, 0);
#ifdef __GLIBC__
#if __GLIBC_PREREQ(2, 34)
		if (!result) result = posix_spawn_file_actions_addclosefrom_np (&actions, 3);
#endif
#endif
		if (!result) result = posix_spawn (&pid, argv.front (), &actions, nullptr, argv.data (), launch.environment);
		posix_spawn_file_actions_destroy (&actions);
	}
	if (!result) {
		g_child_watch_add_full (G_PRIORITY_DEFAULT, pid, finished, new Installation (std::move (launch.installation)),
		                        [] (gpointer p) { delete static_cast<Installation*> (p); });
	}
	g_task_return_int (task, result);
}

void
start (Arguments args, const struct stat& selected, Installation installation)
{
	auto* task = g_task_new (nullptr, nullptr, [] (GObject*, GAsyncResult* result, gpointer) {
		const int code = g_task_propagate_int (G_TASK (result), nullptr);
		if (code == ESTALE) {
			report_failure ("Установщик изменился или недоступен. Выберите файл заново.");
		} else if (code) {
			report_failure (std::string ("Не удалось запустить dawlab-installer. ") + g_strerror (code));
		}
	}, nullptr);
	auto* child = new Launch {std::move (args), selected, std::move (installation)};
	const auto& data = child->installation.target.data;
	if (!data.empty ()) {
		child->environment = g_environ_setenv (child->environment, "XDG_DATA_HOME", data.c_str (), true);
	}
	g_task_set_task_data (task, child, [] (gpointer p) { delete static_cast<Launch*> (p); });
	g_task_run_in_thread (task, spawn_helper);
	g_object_unref (task);
}

struct Compatibility {
	std::string title, text;
};

Compatibility
compat_report (const Arguments& args, int code, const std::string& bytes)
{
	using Json = nlohmann::json;
	const auto doc = Json::parse (bytes, nullptr, false);
	auto check = [] (bool valid) {
		if (!valid) throw std::runtime_error ("compatibility response");
	};
	auto text = [&] (const Json& value) {
		auto s = value.get<std::string> ();
		check (!s.empty () && g_utf8_validate (s.data (), s.size (), nullptr));
		return s;
	};
	check (doc.is_object () && doc.at ("schema").is_number_unsigned () && doc.at ("schema") == 1 &&
	       doc.at ("dry_run") == true);
	const bool ok = doc.at ("ok").get<bool> ();
	const bool ready = doc.at ("ready").get<bool> ();
	const auto key = text (doc.at ("code"));
	const bool named = std::any_of (args.begin (), args.end (), [] (const std::string& arg) {
		return arg == "--prepare-named" || arg.rfind ("--prepare-named=", 0) == 0;
	});
	check (code == (ok ? 0 : 1) && (ok ? key == (ready ? "ready" : named ? "prepare_named" : "prepare_default") : !ready));
	Compatibility report;
	report.title = !ok ? "Проверьте выбранное окружение" : ready ? "Файлы окружения проверены" : "Префикс ещё не создан";
	const auto message = text (doc.at ("message"));
	report.text = message;
	std::string bridge;
	if (ok || doc.contains ("vst")) {
		const auto& vst = doc.at ("vst");
		const bool found = vst.at ("ok").get<bool> ();
		bridge = text (vst.at ("message"));
		if (message != bridge) report.text += "\n\n" + bridge;
		if (ok && !found) report.title += ". Проверьте мост Windows VST";
	}
	if (doc.contains ("warnings")) {
		check (doc.at ("warnings").is_array ());
		for (auto const& item : doc.at ("warnings")) {
			const auto warning = text (item);
			if (warning != bridge && warning != message) report.text += "\n\n" + warning;
		}
	}
	if (doc.contains ("prefix_version")) report.text += "\n\nМетка версии префикса Proton\n" + text (doc.at ("prefix_version"));
	if (doc.contains ("prefix")) report.text += "\n\nПрефикс\n" + text (doc.at ("prefix"));
	if (doc.contains ("loader")) report.text += "\n\nЗагрузчик Wine\n" + text (doc.at ("loader"));
	auto flag = [&] (const char* name) { return std::find (args.begin (), args.end (), name) != args.end (); };
	if (named || flag ("--prepare-default")) {
		report.text += "\n\nПри создании нового префикса";
		report.text += flag ("--dxvk") ? "\nDXVK включён" : "\nDXVK выключен";
		report.text += flag ("--vkd3d") ? "\nVKD3D-Proton включён" : "\nVKD3D-Proton выключен";
	} else {
		report.text += "\n\nДля готового префикса DXVK и VKD3D-Proton остаются без изменений.";
	}
	if (doc.contains ("limits")) report.text += "\n\n" + text (doc.at ("limits"));
	return report;
}

using Completion = std::function<void (const Compatibility&)>;

struct CheckJob {
	Arguments args, environment;
	std::weak_ptr<Completion> done;
	Compatibility result;
};

Compatibility
run_check (CheckJob& job, GCancellable* cancel)
{
	const Compatibility missing {"Проверка окружения недоступна",
	                             "Проверьте наличие и права dawlab-compat-check в поставке DAW Lab. "
	                             "Выбор установщика и отмена по-прежнему доступны."};
	struct stat info;
	if (job.args.empty () || lstat (job.args.front ().c_str (), &info) || !S_ISREG (info.st_mode) ||
	    (info.st_uid != 0 && info.st_uid != getuid ()) || (info.st_mode & (S_ISUID | S_ISGID | 0022)) ||
	    g_cancellable_is_cancelled (cancel)) return missing;

	// Read-only helper only. Never hand off to dawlab-installer, even on a
	// missing helper, bad response or timeout. No shell, PATH lookup or stdin.
	auto* launcher = g_subprocess_launcher_new (GSubprocessFlags (G_SUBPROCESS_FLAGS_STDOUT_PIPE |
	                                                            G_SUBPROCESS_FLAGS_STDERR_SILENCE));
	auto env = as_argv (job.environment);
	auto argv = as_argv (job.args);
	g_subprocess_launcher_set_environ (launcher, env.data ());
	g_subprocess_launcher_set_cwd (launcher, "/");
	auto* process = g_subprocess_launcher_spawnv (launcher, argv.data (), nullptr);
	g_object_unref (launcher);
	if (!process) return missing;

	auto* pipe = g_subprocess_get_stdout_pipe (process);
	std::string bytes;
	char buf[4096];
	gssize n;
	while ((n = g_input_stream_read (pipe, buf, sizeof (buf), cancel, nullptr)) > 0) {
		bytes.append (buf, n);
		if (bytes.size () > 128 * 1024) break;
	}
	int code = -1;
	if (n != 0 || !g_subprocess_wait (process, cancel, nullptr)) {
		g_subprocess_force_exit (process);
	} else if (g_subprocess_get_if_exited (process)) {
		code = g_subprocess_get_exit_status (process);
	}
	g_object_unref (process);
	if (code != 0 && code != 1) return missing;
	return compat_report (job.args, code, bytes);
}

void
begin_check (Arguments args, GCancellable* cancel, const std::shared_ptr<Completion>& done)
{
	Arguments env {"PATH=/usr/bin:/bin", "LC_ALL=C.UTF-8"};
	for (const auto* key : {"HOME", "XDG_DATA_HOME", "DAWLAB_WINDOWS_DATA_HOME"}) {
		if (const auto* value = g_getenv (key)) env.push_back (std::string (key) + "=" + value);
	}
	auto* task = g_task_new (nullptr, cancel, [] (GObject*, GAsyncResult* result, gpointer) {
		const auto& job = *static_cast<CheckJob*> (g_task_get_task_data (G_TASK (result)));
		if (auto notify = job.done.lock ()) (*notify) (job.result);
	}, nullptr);
	auto* job = new CheckJob {std::move (args), std::move (env), done, {}};
	g_task_set_task_data (task, job, [] (gpointer p) { delete static_cast<CheckJob*> (p); });
	g_task_run_in_thread (task, [] (GTask* task, gpointer, gpointer data, GCancellable* cancel) {
		auto& job = *static_cast<CheckJob*> (data);
		try {
			job.result = run_check (job, cancel);
		} catch (const std::exception&) {
			job.result = {"Не удалось прочитать результат проверки", "Проверьте версию dawlab-compat-check."};
		}
		g_task_return_boolean (task, true);
	});
	g_object_unref (task);
}

void
check_environment (Gtk::Window& parent, const Paths& paths, const std::string& dll_dir)
{
	using namespace Gtk;
	Dialog dialog ("Проверка окружения", parent, true);
	dialog.set_default_size (660, 420);
	auto* box = dialog.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (10);
	Label status ("Проверяем файлы окружения…", ALIGN_LEFT, ALIGN_CENTER);
	status.set_line_wrap (true);
	status.set_max_width_chars (66);
	box->pack_start (status, PACK_SHRINK);
	ScrolledWindow scroll;
	scroll.set_policy (POLICY_NEVER, POLICY_AUTOMATIC);
	TextView details;
	details.set_editable (false);
	details.set_cursor_visible (false);
	details.set_wrap_mode (WRAP_CHAR);
	details.get_buffer ()->set_text ("Wine и установщик не запускаются. Можно закрыть окно, чтобы остановить проверку.");
	scroll.add (details);
	box->pack_start (scroll);
	dialog.add_button ("Закрыть", RESPONSE_CLOSE);
	dialog.set_default_response (RESPONSE_CLOSE);
	dialog.show_all_children ();

	auto* cancel = g_cancellable_new ();
	auto* timer = g_timeout_source_new_seconds (20);
	g_source_set_callback (timer, [] (gpointer data) -> gboolean {
		g_cancellable_cancel (G_CANCELLABLE (data));
		return G_SOURCE_REMOVE;
	}, cancel, nullptr);
	g_source_attach (timer, nullptr);
	// The worker owns a snapshot. Closing the dialog drops the only strong
	// reference to the widget callback before requesting cancellation.
	auto done = std::make_shared<Completion> ([&] (const Compatibility& result) {
		g_source_destroy (timer);
		if (g_cancellable_is_cancelled (cancel)) {
			status.set_text ("Время проверки истекло");
			details.get_buffer ()->set_text ("Проверьте доступность выбранных файлов и повторите попытку.");
		} else {
			status.set_text (result.title);
			details.get_buffer ()->set_text (result.text);
		}
	});
	begin_check (compat_arguments (paths, dll_dir), cancel, done);
	dialog.run ();
	done.reset ();
	g_source_destroy (timer);
	g_source_unref (timer);
	g_cancellable_cancel (cancel);
	g_object_unref (cancel);
}

enum class Choice { Exe, Wine, Prefix };

std::string
choose (Gtk::Window& parent, Choice kind)
{
	using namespace Gtk;
	const bool folder = kind == Choice::Prefix;
	FileFilter filter;
	FileChooserDialog picker (parent, folder ? "Выберите папку префикса" :
	                          kind == Choice::Exe ? "Выберите установщик Windows" : "Выберите исполняемый файл Wine / Proton",
	                          folder ? FILE_CHOOSER_ACTION_SELECT_FOLDER : FILE_CHOOSER_ACTION_OPEN);
	picker.set_local_only (true);
	picker.set_select_multiple (false);
	picker.set_create_folders (false);
	if (kind == Choice::Exe) {
		filter.set_name ("Установщики Windows (*.exe)");
		filter.add_custom (FILE_FILTER_FILENAME, [] (const FileFilter::Info& file) { return exe_name (file.filename); });
		picker.add_filter (filter);
	}
	picker.add_button ("Отмена", RESPONSE_CANCEL);
	picker.add_button ("Выбрать", RESPONSE_ACCEPT);
	picker.set_default_response (RESPONSE_ACCEPT);
	return picker.run () == RESPONSE_ACCEPT ? picker.get_filename ().raw () : std::string ();
}

std::string
runtime (const Paths& paths, const Defaults& defaults)
{
	if (!paths.wine.empty ()) return paths.wine;
	return "Комплектный Wine — " + (defaults.wine.empty () ? "путь недоступен" : defaults.wine);
}

std::string
prefix (const Paths& paths, const Defaults& defaults)
{
	if (!paths.prefix.empty ()) return paths.prefix;
	return "Префикс DAW Lab — " + (defaults.prefix.empty () ? "путь недоступен" : defaults.prefix);
}

bool
check_new_prefix (Gtk::Window& parent, const std::string& path)
{
	if (available (path)) return true;
	error (parent, "Имя занято или каталог недоступен. Выберите другое имя. Путь не должен содержать символических ссылок.");
	return false;
}

void
choose_new_prefix (Gtk::Window& parent, Paths& paths, const Defaults& defaults)
{
	using namespace Gtk;
	if (proton (paths) || defaults.data.empty ()) return;
	Dialog dialog ("Новый префикс Wine", parent, true);
	dialog.set_default_size (560, -1);
	auto* box = dialog.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (8);
	Label hint ("Имя от 1 до 48 символов. Допустимы буквы, цифры, «_» и «-».", ALIGN_LEFT, ALIGN_CENTER);
	Entry name;
	name.set_text (paths.named);
	name.set_activates_default ();
	Label path ("", ALIGN_LEFT, ALIGN_CENTER);
	path.set_ellipsize (Pango::ELLIPSIZE_MIDDLE);
	path.set_width_chars (48);
	Label note ("Выбор действует только для этой установки. Папка будет создана после подтверждения запуска установщика.",
	            ALIGN_LEFT, ALIGN_CENTER);
	note.set_line_wrap (true);
	note.set_width_chars (52);
	box->pack_start (hint, PACK_SHRINK);
	box->pack_start (name, PACK_SHRINK);
	box->pack_start (path, PACK_SHRINK);
	box->pack_start (note, PACK_SHRINK);
	dialog.add_button ("Отмена", RESPONSE_CANCEL);
	dialog.add_button ("Выбрать", RESPONSE_ACCEPT);
	dialog.set_default_response (RESPONSE_ACCEPT);
	auto update = [&] {
		const auto target = named_prefix (defaults, name.get_text ().raw ());
		path.set_text (target.empty () ? "Введите допустимое имя без пробелов и точек." : target);
		path.set_tooltip_text (target);
		dialog.set_response_sensitive (RESPONSE_ACCEPT, !target.empty ());
	};
	name.signal_changed ().connect (update);
	update ();
	dialog.show_all_children ();
	name.grab_focus ();
	while (dialog.run () == RESPONSE_ACCEPT) {
		const auto value = name.get_text ().raw ();
		const auto target = named_prefix (defaults, value);
		if (!target.empty () && check_new_prefix (dialog, target)) {
			paths.named = value;
			paths.prefix = target;
			return;
		}
		name.grab_focus ();
	}
}

int
confirm (Gtk::Window& parent, const Paths& paths, const Defaults& defaults)
{
	using namespace Gtk;
	Dialog summary ("Запустить установщик Windows?", parent, true);
	summary.set_default_size (660, 430);
	auto* box = summary.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (10);
	Label warning ("Запускайте только установщики и версии Wine / Proton из доверенных источников. "
	               "Установщик получит доступ к файлам от вашего имени.", ALIGN_LEFT, ALIGN_CENTER);
	warning.set_line_wrap (true);
	warning.set_width_chars (60);
	box->pack_start (warning, PACK_SHRINK);

	ScrolledWindow scroll;
	scroll.set_policy (POLICY_NEVER, POLICY_AUTOMATIC);
	TextView details;
	details.set_editable (false);
	details.set_cursor_visible (false);
	details.set_wrap_mode (WRAP_CHAR);
	details.get_buffer ()->set_text ("Установщик\n" + paths.exe + "\n\nWine / Proton\n" + runtime (paths, defaults) +
	                                 "\n\nПрефикс\n" + prefix (paths, defaults) +
	                                 (!paths.named.empty () || (paths.prefix.empty () && !proton (paths))
	                                    ? std::string (paths.named.empty () ? "\nЕсли префикса нет, DAW Lab создаст его перед установкой."
	                                                                         : "\nСоздать новый префикс перед установкой. Общие настройки не изменятся.") +
	                                      (paths.dxvk ? "\nДобавить DXVK в новый префикс" : "") +
	                                      (paths.vkd3d ? "\nДобавить VKD3D-Proton в новый префикс" : "")
	                                    : "\nВыбранный префикс должен быть подготовлен заранее."));
	scroll.add (details);
	box->pack_start (scroll);
	summary.add_button ("Назад", RESPONSE_APPLY);
	auto* cancel = summary.add_button ("Отмена", RESPONSE_CANCEL);
	summary.add_button ("Запустить установщик", RESPONSE_ACCEPT);
	summary.set_default_response (RESPONSE_CANCEL);
	summary.show_all_children ();
	cancel->grab_focus ();
	return summary.run ();
}

#endif
} // namespace

#ifndef DAWLAB_INSTALLER_TEST
void
show_installer (Gtk::Window& parent, const std::string& format, const std::string& id)
{
	using namespace Gtk;
	Paths paths;
	if (!load_paths (format, id, paths)) {
		error (parent, "Не удалось прочитать сохранённые настройки плагинов. Проверьте профиль и повторите попытку.");
		return;
	}
	struct stat selected {};
	const char* dir = g_getenv ("ARDOUR_DLL_PATH");
	const std::string dll_dir = dir ? dir : "";
	if (!local_path (dll_dir)) {
		error (parent, "Не задан абсолютный путь к компонентам DAW Lab. Запустите программу штатным способом.");
		return;
	}

	const auto* data_home = g_getenv ("DAWLAB_WINDOWS_DATA_HOME");
	const auto defaults = preview (dll_dir, data_home && *data_home ? data_home : g_getenv ("XDG_DATA_HOME"), g_getenv ("HOME"));
	Dialog form ("Установка плагина Windows", parent, true);
	form.set_default_size (660, -1);
	auto* box = form.get_vbox ();
	box->set_border_width (12);
	box->set_spacing (12);
	Label note (format.empty () ? "Загружены общие настройки плагинов." : "Загружены настройки выбранного плагина.",
	            ALIGN_LEFT, ALIGN_CENTER);
	box->pack_start (note, PACK_SHRINK);
	Table fields (3, 3, false);
	fields.set_row_spacings (8);
	fields.set_col_spacings (12);
	box->pack_start (fields, PACK_SHRINK);
	Label setup, wine, directory;
	Button named ("Новый префикс…");
	auto refresh = [&] {
		wine.set_text (runtime (paths, defaults));
		wine.set_tooltip_text (runtime (paths, defaults));
		directory.set_text (paths.named.empty () ? prefix (paths, defaults) : "Новый — " + paths.prefix);
		directory.set_tooltip_text (prefix (paths, defaults));
		named.set_sensitive (!proton (paths) && !defaults.data.empty ());
	};
	auto row = [&] (int n, const char* title, Label& value, Choice kind) {
		auto* label = manage (new Label (title, ALIGN_LEFT, ALIGN_CENTER));
		auto* button = manage (new Button ("Выбрать…"));
		value.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
		value.set_ellipsize (Pango::ELLIPSIZE_MIDDLE);
		value.set_width_chars (28);
		fields.attach (*label, 0, 1, n, n + 1, FILL, FILL);
		fields.attach (value, 1, 2, n, n + 1, FILL | EXPAND, FILL);
		fields.attach (*button, 2, 3, n, n + 1, FILL, FILL);
		button->signal_clicked ().connect ([&, kind, display = &value] {
			const auto path = choose (form, kind);
			if (path.empty ()) return;
			if (!local_path (path)) {
				error (form, "Выберите локальный путь в UTF-8 без управляющих символов.");
				return;
			}
			if (kind == Choice::Exe) {
				struct stat info;
				if (!installer_file (path, info)) {
					error (form, "Выберите доступный для чтения локальный файл .exe.");
					return;
				}
				paths.exe = path;
				selected = info;
				form.set_response_sensitive (RESPONSE_ACCEPT, true);
			} else if (kind == Choice::Wine) {
				if (!g_file_test (path.c_str (), G_FILE_TEST_IS_REGULAR) || access (path.c_str (), X_OK)) {
					error (form, "Выберите исполняемый файл Wine или Proton.");
					return;
				}
				if (!paths.named.empty () && std::filesystem::path (path).filename () == "proton") {
					error (form, "Для Proton сначала выберите готовый префикс.");
					return;
				}
				paths.wine = path;
			} else {
				paths.named.clear ();
				paths.prefix = path;
			}
			display->set_text (path);
			display->set_tooltip_text (path);
			refresh ();
		});
	};
	row (0, "Установщик", setup, Choice::Exe);
	row (1, "Wine / Proton", wine, Choice::Wine);
	row (2, "Префикс", directory, Choice::Prefix);
	setup.set_text ("Выберите локальный файл .exe");
	refresh ();
	HBox actions (false, 8);
	Button bundled ("Использовать комплектный Wine"), managed ("Выбрать префикс DAW Lab");
	managed.set_tooltip_text ("При первом запуске Wine будет создан отдельный префикс DAW Lab.");
	actions.pack_start (bundled, PACK_SHRINK);
	actions.pack_start (managed, PACK_SHRINK);
	actions.pack_end (named, PACK_SHRINK);
	named.set_tooltip_text ("Выбрать отдельный префикс для одной установки. Для Proton нужен готовый префикс.");
	bundled.signal_clicked ().connect ([&] { paths.wine.clear (); refresh (); });
	managed.signal_clicked ().connect ([&] { paths.named.clear (); paths.prefix.clear (); refresh (); });
	named.signal_clicked ().connect ([&] { choose_new_prefix (form, paths, defaults); refresh (); });
	box->pack_start (actions, PACK_SHRINK);
	Label once ("Изменения действуют только для этого запуска. Сохранённые настройки останутся прежними.",
	            ALIGN_LEFT, ALIGN_CENTER);
	once.set_line_wrap (true);
	once.set_width_chars (64);
	box->pack_start (once, PACK_SHRINK);
	auto* diagnose = form.add_button ("Проверить окружение", RESPONSE_HELP);
	form.get_action_area ()->set_child_secondary (*diagnose);
	diagnose->set_tooltip_text ("Проверить Wine, префикс и мост VST без установки. Можно до выбора EXE.");
	form.add_button ("Отмена", RESPONSE_CANCEL);
	form.add_button ("Проверить и продолжить…", RESPONSE_ACCEPT);
	form.set_response_sensitive (RESPONSE_ACCEPT, false);
	form.set_default_response (RESPONSE_CANCEL);
	form.show_all_children ();

	while (true) {
		const int response = form.run ();
		if (response != RESPONSE_HELP && response != RESPONSE_ACCEPT) return;
		if (!paths.named.empty () && !check_new_prefix (form, paths.prefix)) continue;
		if (response == RESPONSE_HELP) {
			check_environment (form, paths, dll_dir);
			continue;
		}
		if (!same_installer (paths.exe, selected)) {
			error (form, "Установщик изменился или недоступен. Выберите файл заново.");
			continue;
		}
		const auto answer = confirm (form, paths, defaults);
		if (answer == RESPONSE_APPLY) continue;
		if (answer == RESPONSE_ACCEPT && !paths.named.empty () && !check_new_prefix (form, paths.prefix)) continue;
		auto args = arguments (paths, dll_dir, answer == RESPONSE_ACCEPT);
		if (!args.empty ()) start (std::move (args), selected, Installation (paths, defaults));
		return;
	}
}
#endif
} // namespace DAWLab

#ifdef DAWLAB_INSTALLER_TEST
// Link with lab_plugin_policy.cc and GLib only, in a disposable profile.
// The process launcher and all GUI code are absent from this test binary.
#include <glib/gstdio.h>

int
main (int argc, char** argv)
{
	using namespace DAWLab;
	if (argc != 2 || !local_path (argv[1]) || g_strcmp0 (argv[1], g_getenv ("XDG_CONFIG_HOME")) ||
	    g_strcmp0 (argv[1], g_getenv ("HOME"))) return 2;
	const std::string dir = std::string (argv[1]) + "/dawlab9";
	if (g_mkdir (dir.c_str (), 0700) != 0) return 2;
	const auto config = dir + "/plugin-hosts.ini";
	Paths loaded;
	g_assert_true (load_paths ("", "", loaded));
	g_assert_true (loaded.exe.empty () && loaded.wine.empty () && loaded.prefix.empty ());
	const char ini[] =
	    "[Policy]\nversion=1\ngeneration=00acb062-c023-438e-834a-e791c5769222\n"
	    "[Defaults]\nhost=Auto\nwine=/opt/My Wine/bin/wine\nprefix=/opt/Prefix\ndxvk=false\nvkd3d=false\n"
	    "[Plugin Windows_VST MTIz]\nprefix=/opt/Other\n"
	    "[Plugin VST3 MTIz]\nwine=\n";
	g_assert_true (g_file_set_contents (config.c_str (), ini, -1, nullptr));
	g_assert_true (load_paths ("", "", loaded));
	g_assert_true (loaded.wine == "/opt/My Wine/bin/wine" && loaded.prefix == "/opt/Prefix");
	g_assert_true (load_paths ("Windows_VST", "123", loaded));
	g_assert_true (loaded.wine == "/opt/My Wine/bin/wine" && loaded.prefix == "/opt/Other");
	loaded.wine.clear ();
	loaded.prefix.clear ();
	g_assert_true (load_paths ("VST3", "123", loaded));
	g_assert_true (loaded.wine.empty () && loaded.prefix == "/opt/Prefix");
	g_assert_false (load_paths ("VST3", "", loaded));
	g_assert_false (load_paths ("", "123", loaded));
	char* after = nullptr;
	g_assert_true (g_file_get_contents (config.c_str (), &after, nullptr, nullptr));
	g_assert_cmpstr (after, ==, ini);
	g_free (after);
	g_assert_true (g_file_set_contents (config.c_str (), "invalid", -1, nullptr));
	g_assert_false (load_paths ("", "", loaded));
	g_assert_cmpint (g_unlink (config.c_str ()), ==, 0);

	const std::string exe = dir + "/Установка '$HOME' \"test\" ; $(echo x) & <p>.ExE";
	const std::string wine = dir + "/Proton 9/bin/wine";
	const std::string prefix = dir + "/Prefix $USER & plugins";
	const auto bundled = preview (dir + "/lib/ardour9/", dir.c_str (), argv[1]);
	g_assert_true (bundled.wine == dir + "/runtime/wine/bin/wine");
	g_assert_true (bundled.prefix == dir + "/dawlab9/windows/default/pfx");
	Paths one_time {exe, wine, prefix, true, true};
	const Installation first (one_time, bundled);
	one_time.wine.clear ();
	one_time.prefix.clear ();
	const Installation second (one_time, bundled);
	g_assert_true (first.file == exe && first.target.wine == wine && first.target.prefix == prefix);
	g_assert_true (first.target.root == dir && first.target.data == dir);
	g_assert_true (second.target.wine == bundled.wine && second.target.prefix == bundled.prefix);
	g_assert_true (first.succeeded (0));
	g_assert_false (first.succeeded (17 << 8));
	g_assert_false (first.succeeded (SIGTERM));
	g_assert_false (first.succeeded (0x7f));
	const auto fallback = preview (dir + "/lib/ardour9", "", argv[1]);
	g_assert_true (fallback.prefix == std::string (argv[1]) + "/.local/share/dawlab9/windows/default/pfx");
	g_assert_true (preview (dir, "relative", argv[1]).prefix.empty ());
	const std::string helper = dir + "/dawlab-installer";
	const auto compat = dir + "/dawlab-compat-check";
	g_assert_true (compat_arguments ({}, dir) == Arguments ({compat, "--prepare-default"}));
	g_assert_true (compat_arguments ({"", wine, "", true, true}, dir) ==
	               Arguments ({compat, "--wine", wine, "--prepare-default", "--dxvk", "--vkd3d"}));
	g_assert_true (compat_arguments ({"", "/opt/proton", ""}, dir) == Arguments ({compat, "--wine", "/opt/proton"}));
	g_assert_true (compat_arguments ({"", "relative", ""}, dir).empty ());
	g_assert_cmpint (helper_status (helper), ==, ENOENT);
	g_assert_true (g_file_set_contents (helper.c_str (), "non-executable mock", -1, nullptr));
	g_assert_cmpint (g_chmod (helper.c_str (), 0600), ==, 0);
	g_assert_cmpint (helper_status (helper), ==, EACCES);
	g_assert_true (g_file_set_contents (exe.c_str (), "inert fixture", -1, nullptr));
	g_assert_cmpint (g_chmod (exe.c_str (), 0600), ==, 0);
	g_assert_cmpint (access (exe.c_str (), X_OK), !=, 0);
	struct stat selected;
	g_assert_true (installer_file (exe, selected));
	g_assert_true (same_installer (exe, selected));

	auto verify = [&] (const Paths& paths, const Arguments& expected) {
		g_assert_true (arguments (paths, dir, false).empty ());
		auto args = arguments (paths, dir + "/", true);
		g_assert_true (args == expected);
		auto checker = expected;
		checker[0] = compat;
		g_assert_true (compat_arguments (paths, dir) == checker);
		auto raw = as_argv (args);
		g_assert_cmpuint (raw.size (), ==, expected.size () + 1);
		g_assert_null (raw.back ());
		for (size_t i = 0; i < expected.size (); ++i) {
			g_assert_cmpstr (raw[i], ==, expected[i].c_str ());
		}
	};
	verify ({exe, "", ""}, {helper, "--exe", exe, "--prepare-default"});
	verify ({exe, wine, ""}, {helper, "--exe", exe, "--wine", wine, "--prepare-default"});
	verify ({exe, wine, "", true, true}, {helper, "--exe", exe, "--wine", wine, "--prepare-default", "--dxvk", "--vkd3d"});
	verify ({exe, "/opt/proton", ""}, {helper, "--exe", exe, "--wine", "/opt/proton"});
	verify ({exe, wine, prefix, true, true}, {helper, "--exe", exe, "--wine", wine, "--prefix", prefix});
	verify ({exe, "", prefix}, {helper, "--exe", exe, "--prefix", prefix});
	verify ({exe, wine, prefix}, {helper, "--exe", exe, "--wine", wine, "--prefix", prefix});
	const std::string name = "Студия_演-٩";
	const auto path = named_prefix (bundled, name);
	g_assert_true (path == dir + "/dawlab9/windows/named/" + name + "/pfx");
	g_assert_true (named_prefix (fallback, name) == std::string (argv[1]) + "/.local/share/dawlab9/windows/named/" + name + "/pfx");
	g_assert_true (available (path));
	verify ({exe, wine, path, true, true, name},
	        {helper, "--exe", exe, "--wine", wine, "--prefix", path, "--prepare-named", name, "--dxvk", "--vkd3d"});
	const auto dash = named_prefix (bundled, "--help");
	verify ({exe, "", dash, false, false, "--help"},
	        {helper, "--exe", exe, "--prefix", dash, "--prepare-named=--help"});
	g_assert_true (arguments ({exe, "/opt/proton", path, false, false, name}, dir, true).empty ());
	g_assert_true (arguments ({exe, "", path, false, false, "Другой"}, dir, true).empty ());
	g_assert_true (arguments ({exe, "", "", false, false, name}, dir, true).empty ());
	for (const auto* invalid : {"", "..", "one.two", "two words", "a/b", "a\\b", "1\t2", "²", "Ⅳ", "👍", "\xff"}) {
		g_assert_true (named_prefix (bundled, invalid).empty ());
	}
	std::string long_name;
	for (int n = 0; n < 48; ++n) long_name += "я";
	g_assert_true (valid_name (long_name));
	g_assert_false (valid_name (long_name + "я"));
	g_assert_false (valid_name (std::string ("a\0b", 3)));
	const auto named = std::filesystem::path (path).parent_path ();
	g_assert_cmpint (g_mkdir_with_parents (named.c_str (), 0700), ==, 0);
	g_assert_false (available (path));
	g_assert_cmpint (g_rmdir (named.c_str ()), ==, 0);
	g_assert_cmpint (symlink ("absent", named.c_str ()), ==, 0);
	g_assert_false (available (path));
	g_assert_cmpint (g_unlink (named.c_str ()), ==, 0);
	for (auto current = named.parent_path (); current != dir; current = current.parent_path ()) {
		g_assert_cmpint (g_rmdir (current.c_str ()), ==, 0);
	}

	for (std::string invalid : {"", "setup.exe", "//server/setup.exe", "file:///setup.exe", "/setup.exe.zip",
	                            "/line\nsetup.exe", "/bad\u202ename.exe"}) {
		g_assert_true (arguments ({invalid, "", ""}, dir, true).empty ());
	}
	g_assert_true (arguments ({exe, "wine", ""}, dir, true).empty ());
	g_assert_true (arguments ({exe, "", "../prefix"}, dir, true).empty ());
	g_assert_true (arguments ({exe, "", ""}, "lib", true).empty ());
	g_assert_true (arguments ({exe, "", ""}, "", true).empty ());
	g_assert_true (arguments ({dir + std::string ("/bad\0.exe", 9), "", ""}, dir, true).empty ());
	g_assert_true (g_file_set_contents (exe.c_str (), "changed", -1, nullptr));
	g_assert_false (same_installer (exe, selected));
	g_assert_cmpint (g_unlink (exe.c_str ()), ==, 0);
	g_assert_false (same_installer (exe, selected));
	g_assert_cmpint (g_mkdir (exe.c_str (), 0700), ==, 0);
	g_assert_false (installer_file (exe, selected));
	g_assert_cmpint (g_rmdir (exe.c_str ()), ==, 0);
	g_assert_cmpint (g_unlink (helper.c_str ()), ==, 0);
	g_assert_cmpint (g_rmdir (dir.c_str ()), ==, 0);
	g_print ("PASS  policy, installer argv, cancellation, local paths and changed file\n");
	return 0;
}
#endif
