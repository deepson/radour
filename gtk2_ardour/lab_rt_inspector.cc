// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_rt_inspector.h"

#if defined(__linux__)
#include <algorithm>
#include <cerrno>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <functional>
#include <iomanip>
#include <limits>
#include <locale>
#include <memory>
#include <optional>
#include <set>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

#include <dirent.h>
#include <fcntl.h>
#include <gio/gio.h>
#include <linux/capability.h>
#include <sched.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <unistd.h>

#include <ytkmm/accelgroup.h>
#include <ytkmm/box.h>
#include <ytkmm/button.h>
#include <ytkmm/clipboard.h>
#include <ytkmm/dialog.h>
#include <ytkmm/notebook.h>
#include <ytkmm/scrolledwindow.h>
#include <ytkmm/textview.h>
#else
#include <ytkmm/messagedialog.h>
#endif

namespace DAWLab {
#if defined(__linux__)
namespace {

struct PolicyRange {
	unsigned count = 0;
	unsigned low = 0;
	unsigned high = 0;

	void add (unsigned priority)
	{
		low = count ? std::min (low, priority) : priority;
		high = std::max (high, priority);
		++count;
	}
};

struct ThreadCounts {
	unsigned processes = 0;
	PolicyRange other, rr, fifo;
	unsigned remaining = 0;

	void add (unsigned policy, unsigned priority)
	{
		switch (policy) {
		case SCHED_OTHER: other.add (priority); break;
		case SCHED_RR:    rr.add (priority); break;
		case SCHED_FIFO:  fifo.add (priority); break;
		default:          ++remaining; break;
		}
	}
};

struct ThreadSnapshot {
	ThreadCounts studio, bridge;
	bool incomplete = false;
	bool limited = false;
};

// Keep a proc directory open across identity checks. An exited PID's descriptor
// cannot be redirected to a later process with the same numeric name.
struct ProcFd {
	int fd;
	ProcFd (int parent, const char* name, bool directory = true)
		: fd (openat (parent, name, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK | (directory ? O_DIRECTORY : 0))) {}
	~ProcFd () { if (fd >= 0) close (fd); }
	ProcFd (const ProcFd&) = delete;
	ProcFd& operator= (const ProcFd&) = delete;
};

template<typename T>
bool decimal (std::string_view text, T& value)
{
	if (text.empty ()) return false;
	const auto end = text.data () + text.size ();
	const auto result = std::from_chars (text.data (), end, value);
	return result.ec == std::errc {} && result.ptr == end;
}

struct TaskStat {
	unsigned id = 0, parent = 0, priority = 0, policy = 0;
	uint64_t start = 0;

	bool same_process (const TaskStat& b) const { return id == b.id && parent == b.parent && start == b.start; }
};

bool
parse_stat (std::string_view text, unsigned expected, TaskStat& task)
{
	// Linux proc stat fields. comm can contain whitespace, newlines and ')'.
	const auto open = text.find (" (");
	const auto close = text.rfind (") ");
	if (open == text.npos || close == text.npos || close <= open ||
	    !decimal (text.substr (0, open), task.id) || task.id != expected) return false;
	text.remove_prefix (close + 2);
	for (unsigned field = 3; field <= 41; ++field) {
		auto end = text.find_first_of (" \n");
		if (!end || end == text.npos) return false;
		const auto v = text.substr (0, end);
		if ((field == 3 && (v == "Z" || v == "X" || v == "x")) ||
		    (field == 4 && !decimal (v, task.parent)) ||
		    (field == 22 && !decimal (v, task.start)) ||
		    (field == 40 && !decimal (v, task.priority)) ||
		    (field == 41 && !decimal (v, task.policy))) return false;
		text.remove_prefix (end + 1);
	}
	const bool rt = task.policy == SCHED_RR || task.policy == SCHED_FIFO;
	return task.priority <= 99 && (task.priority != 0) == rt;
}

struct ProcScan {
	using Clock = std::chrono::steady_clock;
	int root;
	unsigned reader;
	GCancellable* cancel;
	Clock::time_point deadline = Clock::now () + std::chrono::milliseconds (150);
	ThreadSnapshot result {};
	std::set<unsigned> seen {};
	unsigned tasks = 0, reads = 0;
	size_t map_bytes = 0;

	bool stop ()
	{
		if (reads >= 8192 || Clock::now () >= deadline ||
		    (cancel && g_cancellable_is_cancelled (cancel))) {
			result.limited = true;
			return true;
		}
		return false;
	}

	bool read_file (int dir, const char* name, std::string& data)
	{
		if (stop ()) return false;
		ProcFd file (dir, name, false);
		if (file.fd < 0) return false;
		char buf[8192];
		data.clear ();
		while (!stop ()) {
			++reads;
			const auto n = read (file.fd, buf, sizeof (buf));
			if (n < 0) return false;
			if (!n) return true;
			if (data.size () + n > sizeof (buf)) {
				result.limited = true;
				return false;
			}
			data.append (buf, n);
		}
		return false;
	}

	bool identity (int dir, unsigned id, TaskStat& stat)
	{
		std::string data;
		return read_file (dir, "stat", data) && parse_stat (data, id, stat);
	}

	bool children (int dir, std::vector<unsigned>& ids)
	{
		std::string text;
		if (!read_file (dir, "children", text)) return false;
		std::istringstream input (text);
		input.imbue (std::locale::classic ());
		std::string token;
		while (input >> token) {
			unsigned id;
			if (!decimal (token, id) || !id) return false;
			if (ids.size () >= 32) {
				result.limited = true;
				return false;
			}
			ids.push_back (id);
		}
		return true;
	}

	bool bridge (int dir)
	{
		// Avoid opening maps of non-Wine children. No cmdline, environment,
		// project paths or process names leave this worker.
		char exe[4096];
		const auto size = readlinkat (dir, "exe", exe, sizeof (exe));
		if (size <= 0 || size_t (size) == sizeof (exe)) {
			result.incomplete = true;
			return false;
		}
		const std::string_view path (exe, size);
		const auto leaf = path.substr (path.rfind ('/') + 1);
		if (leaf != "wine" && leaf != "wine64" && leaf != "wine-preloader" && leaf != "wine64-preloader") return false;
		ProcFd maps (dir, "maps", false);
		if (maps.fd < 0) {
			result.incomplete = true;
			return false;
		}
		// Stop at the first executable host mapping. Keep at most one
		// partial line between bounded reads, never the entire address map.
		char buf[8192];
		std::string pending;
		size_t bytes = 0;
		while (!stop ()) {
			const auto available = std::min (1024 * 1024u - bytes, 4 * 1024 * 1024u - map_bytes);
			if (!available || pending.size () > sizeof (buf)) {
				result.limited = true;
				return false;
			}
			++reads;
			const auto n = read (maps.fd, buf, std::min (available, sizeof (buf)));
			if (n <= 0) {
				if (n < 0) result.incomplete = true;
				return false;
			}
			bytes += n;
			map_bytes += n;
			pending.append (buf, n);
			std::string_view lines (pending);
			for (auto end = lines.find ('\n'); end != lines.npos; end = lines.find ('\n')) {
				const auto line = lines.substr (0, end);
				const auto slash = line.rfind ('/');
				const auto name = line.substr (slash + 1);
				if ((name == "yabridge-host.exe.so" || name == "yabridge-host-32.exe.so") &&
				    line.find (" r-xp ") < line.find ('/') && line.find (" /") < slash) return true;
				lines.remove_prefix (end + 1);
			}
			pending.erase (0, pending.size () - lines.size ());
		}
		return false;
	}

	void visit (int proc, const TaskStat& process, unsigned depth)
	{
		const bool collect = !depth || bridge (proc);
		if (stop ()) return;
		// Accumulate locally and discard this branch if its identity changes.
		const ThreadCounts previous = result.bridge;
		auto& counts = depth ? result.bridge : result.studio;
		ProcFd directory (proc, "task");
		DIR* raw = directory.fd < 0 ? nullptr : fdopendir (directory.fd);
		if (!raw) {
			result.incomplete = true;
			return;
		}
		directory.fd = -1; // fdopendir owns it now.
		auto close_dir = [] (DIR* dir) { closedir (dir); };
		std::unique_ptr<DIR, decltype (close_dir)> list (raw, close_dir);
		if (collect) ++counts.processes;
		while (!stop ()) {
			errno = 0;
			auto* entry = readdir (raw);
			if (!entry) {
				if (errno) result.incomplete = true;
				break;
			}
			unsigned tid;
			if (!decimal (entry->d_name, tid) || !tid || tid == reader) continue;
			if (++tasks > 1024) {
				result.limited = true;
				break;
			}
			ProcFd thread (dirfd (raw), entry->d_name);
			TaskStat task;
			if (thread.fd < 0 || (collect && (!identity (thread.fd, tid, task) ||
			    task.parent != process.parent || task.start < process.start))) {
				result.incomplete = true;
				continue;
			}
			if (collect) counts.add (task.policy, task.priority);
			std::vector<unsigned> ids;
			if (!children (thread.fd, ids)) result.incomplete = true;
			for (auto id : ids) {
				if (stop ()) break;
				if (depth >= 3 || seen.size () >= 33) {
					result.limited = true;
					break;
				}
				if (!seen.insert (id).second) {
					result.incomplete = true;
					continue;
				}
				ProcFd child (root, std::to_string (id).c_str ());
				std::vector<unsigned> current;
				struct stat owner {};
				TaskStat start;
				// Pin the directory, then reconfirm the kernel's child link
				// before inspecting even the child's scheduling metadata.
				if (child.fd < 0 || !children (thread.fd, current) ||
				    std::find (current.begin (), current.end (), id) == current.end () ||
				    fstat (child.fd, &owner) || owner.st_uid != geteuid () ||
				    !identity (child.fd, id, start) || start.parent != process.id || start.start < process.start) {
					result.incomplete = true;
					continue;
				}
				visit (child.fd, start, depth + 1);
			}
		}
		TaskStat end;
		if (!identity (proc, process.id, end) || !process.same_process (end)) {
			result.incomplete = true;
			result.bridge = previous;
			if (!depth) result.studio = {};
		}
	}
};

ThreadSnapshot
inspect_threads (int root, unsigned self, unsigned reader, GCancellable* cancel)
{
	ProcScan scan {root, reader, cancel};
	ProcFd proc (root, std::to_string (self).c_str ());
	TaskStat me;
	if (proc.fd < 0 || !scan.identity (proc.fd, self, me)) {
		scan.result.incomplete = true;
		return scan.result;
	}
	scan.seen.insert (self);
	scan.visit (proc.fd, me, 0);
	return scan.result;
}

ThreadSnapshot
own_threads (GCancellable* cancel)
{
	ProcFd root (AT_FDCWD, "/proc");
	char identity[32];
	const auto n = readlinkat (root.fd, "self", identity, sizeof (identity));
	unsigned me;
	if (n <= 0 || !decimal (std::string_view (identity, n), me) || me != unsigned (getpid ())) {
		ThreadSnapshot missing;
		missing.incomplete = true;
		return missing;
	}
	return inspect_threads (root.fd, me, unsigned (syscall (SYS_gettid)), cancel);
}

using OnThreads = std::function<void (const ThreadSnapshot&)>;

void
begin_snapshot (GCancellable* cancel, const std::shared_ptr<OnThreads>& done)
{
	struct Job {
		std::weak_ptr<OnThreads> done;
		ThreadSnapshot result;
	};
	auto* task = g_task_new (nullptr, cancel, [] (GObject*, GAsyncResult* result, gpointer) {
		const auto& job = *static_cast<Job*> (g_task_get_task_data (G_TASK (result)));
		if (auto notify = job.done.lock ()) (*notify) (job.result);
	}, nullptr);
	g_task_set_task_data (task, new Job {done, {}}, [] (gpointer p) { delete static_cast<Job*> (p); });
	g_task_run_in_thread (task, [] (GTask* task, gpointer, gpointer data, GCancellable* cancel) {
		auto& job = *static_cast<Job*> (data);
		try {
			job.result = own_threads (cancel);
		} catch (...) {
			job.result.incomplete = true;
		}
		g_task_return_boolean (task, true);
	});
	g_object_unref (task);
}

using Limits = std::optional<rlimit>;

struct Snapshot {
	Limits rtprio;
	Limits memlock;
	std::optional<bool> sys_nice;
	std::optional<bool> ipc_lock;
	uint64_t ram = 0;
	int fifo_min = -1;
	int fifo_max = -1;
	int scheduler = -1;
	int priority = -1;
	double rate = 0;
	unsigned frames = 0;
	std::optional<ThreadSnapshot> threads;

	int fifo (int offset) const
	{
		// PBD's default ALSA reference, before engine or environment overrides.
		return fifo_min < 0 || fifo_max < fifo_min ? -1 : std::max (fifo_min, fifo_max - 19 - offset);
	}

	double period (unsigned block) const { return block * 1000000.0 / rate; }
};

Limits
limits (int resource)
{
	rlimit pair {};
	if (getrlimit (resource, &pair) != 0) {
		return {};
	}
	return pair;
}

Snapshot
capture (double rate, unsigned frames)
{
	Snapshot s;
	s.rate = std::isfinite (rate) && rate >= 1 && rate <= 2147483647 ? rate : 0;
	s.frames = frames;
	s.rtprio = limits (RLIMIT_RTPRIO);
	s.memlock = limits (RLIMIT_MEMLOCK);
	s.fifo_min = sched_get_priority_min (SCHED_FIFO);
	s.fifo_max = sched_get_priority_max (SCHED_FIFO);
	s.scheduler = sched_getscheduler (0);
	sched_param param {};
	if (sched_getparam (0, &param) == 0) {
		s.priority = param.sched_priority;
	}

	// Query the caller only. Keep just two effective bits, never the whole mask.
#ifdef SYS_capget
	__user_cap_header_struct header { _LINUX_CAPABILITY_VERSION_3, 0 };
	__user_cap_data_struct caps[_LINUX_CAPABILITY_U32S_3] {};
	if (syscall (SYS_capget, &header, caps) == 0) {
		s.sys_nice = (caps[0].effective & (1u << CAP_SYS_NICE)) != 0;
		s.ipc_lock = (caps[0].effective & (1u << CAP_IPC_LOCK)) != 0;
	}
#endif
	const auto pages = sysconf (_SC_PHYS_PAGES);
	const auto size = sysconf (_SC_PAGESIZE);
	if (pages > 0 && size > 0 && uint64_t (pages) <= UINT64_MAX / uint64_t (size)) {
		s.ram = uint64_t (pages) * size;
	}
	return s;
}

const char*
policy_name (int policy)
{
	switch (policy & ~SCHED_RESET_ON_FORK) {
	case SCHED_OTHER: return "OTHER";
	case SCHED_FIFO:  return "FIFO";
	case SCHED_RR:    return "RR";
	case SCHED_BATCH: return "BATCH";
	case SCHED_IDLE:  return "IDLE";
	case 6:           return "DEADLINE";
	case 7:           return "EXT";
	default:          return "unknown";
	}
}

struct Warning {
	const char* code;
	std::string text;
};

std::vector<Warning>
warnings (const Snapshot& s)
{
	std::vector<Warning> result;
	if (!s.sys_nice.value_or (false)) {
		if (!s.rtprio || s.fifo (0) < 0) {
			result.push_back ({ "rtprio_unknown", "Не удалось сравнить лимит приоритета с настройками ALSA по умолчанию." });
		} else if (s.rtprio->rlim_cur != RLIM_INFINITY && s.rtprio->rlim_cur < rlim_t (s.fifo (0))) {
			result.push_back ({ "rtprio_low", "Лимит приоритета ниже ориентира ALSA по умолчанию (" + std::to_string (s.fifo (0)) +
			                                   "). Возможен переход к обычному планированию." });
		}
	}
	if (!s.ipc_lock.value_or (false)) {
		if (!s.memlock) {
			result.push_back ({ "memlock_unknown", "Не удалось прочитать лимит закрепления памяти." });
		} else if (s.memlock->rlim_cur != RLIM_INFINITY && (!s.ram || s.memlock->rlim_cur < s.ram - s.ram / 4)) {
			// Equivalent to 4 * lock < 3 * ram without overflowing either product.
			result.push_back ({ "memlock_limited", s.ram
			                 ? "Лимит закрепления памяти меньше 75 % ОЗУ. Это ориентир. Потребность проекта в памяти не измерялась."
			                 : "Закрепление памяти ограничено. Для сравнения не удалось определить объём ОЗУ." });
		}
	}
	if (s.frames && s.frames * 1000.0 <= s.rate) {
		result.push_back ({ "short_cycle", "На блок остаётся не больше 1 мс. При щелчках проверьте работу с более крупным блоком." });
	}
	return result;
}

std::string
number (double value, int decimals)
{
	std::ostringstream out;
	out.imbue (std::locale::classic ());
	if (decimals >= 0) {
		out << std::fixed << std::setprecision (decimals);
	} else {
		out << std::setprecision (std::numeric_limits<double>::max_digits10);
	}
	out << value;
	return out.str ();
}

std::string
json_limit (const Limits& pair)
{
	auto value = [] (rlim_t n) { return n == RLIM_INFINITY ? "\"unlimited\"" : std::to_string (n); };
	return "{\"soft\": " + (pair ? value (pair->rlim_cur) : std::string ("null")) +
	       ", \"hard\": " + (pair ? value (pair->rlim_max) : std::string ("null")) + "}";
}

std::string
thread_json (const ThreadCounts& counts)
{
	auto range = [] (const PolicyRange& r) {
		return "{\"count\": " + std::to_string (r.count) +
		       ", \"priority_min\": " + (r.count ? std::to_string (r.low) : "null") +
		       ", \"priority_max\": " + (r.count ? std::to_string (r.high) : "null") + "}";
	};
	return "{\"processes\": " + std::to_string (counts.processes) +
	       ", \"OTHER\": " + range (counts.other) + ", \"RR\": " + range (counts.rr) +
	       ", \"FIFO\": " + range (counts.fifo) + ", \"other_policies\": " + std::to_string (counts.remaining) + "}";
}

struct Report {
	Snapshot data;
	std::set<unsigned> blocks { 32, 64, 128, 256, 512, 1024 };
	std::vector<Warning> issues;

	explicit Report (Snapshot s) : data (s), issues (warnings (s))
	{
		if (s.frames) {
			blocks.insert (s.frames);
		}
	}

	std::string json () const
	{
		// Only fixed keys, known tokens and numbers. No names, paths, IDs or free text.
		const auto& s = data;
		auto integer = [] (int n) { return n < 0 ? "null" : std::to_string (n); };
		auto flag = [] (std::optional<bool> b) { return !b ? "null" : *b ? "true" : "false"; };
		auto period = [&s] (unsigned n) { return s.rate && n ? number (s.period (n), 6) : "null"; };
		std::ostringstream out;
		out.imbue (std::locale::classic ());
		out << "{\n  \"schema_version\": 1,\n  \"scope\": \"linux_control_thread\",\n"
		    << "  \"audio\": {\n    \"sample_rate_hz\": " << (s.rate ? number (s.rate, -1) : "null")
		    << ",\n    \"block_size_frames\": " << (s.frames ? std::to_string (s.frames) : "null")
		    << ",\n    \"period_us\": " << period (s.frames)
		    << ",\n    \"device_supported\": null,\n    \"compare_at_requested_rate\": [";
		const char* sep = "";
		for (auto n : blocks) {
			out << sep << "\n      {\"frames\": " << n << ", \"period_us\": " << period (n) << "}";
			sep = ",";
		}
		out << "\n    ]\n  },\n  \"scheduler\": {\n    \"policy\": "
		    << (s.scheduler < 0 ? "null" : std::string ("\"") + policy_name (s.scheduler) + "\"")
		    << ",\n    \"priority\": " << integer (s.priority)
		    << ",\n    \"rtprio\": " << json_limit (s.rtprio)
		    << ",\n    \"memlock_bytes\": " << json_limit (s.memlock)
		    << ",\n    \"cap_sys_nice\": " << flag (s.sys_nice)
		    << ",\n    \"cap_ipc_lock\": " << flag (s.ipc_lock)
		    << ",\n    \"alsa_default_fifo\": {\"main\": " << integer (s.fifo (0))
		    << ", \"proc\": " << integer (s.fifo (2)) << "}\n  },\n  \"warnings\": [";
		sep = "";
		for (auto const& issue : issues) {
			out << sep << "{\"code\": \"" << issue.code << "\"}";
			sep = ", ";
		}
		out << "]";
		if (s.threads) {
			const auto& t = *s.threads;
			out << ",\n  \"thread_snapshot\": {\n    \"scope\": \"self_and_confirmed_descendants\","
			    << "\n    \"incomplete\": " << (t.incomplete || t.limited ? "true" : "false")
			    << ",\n    \"limited\": " << (t.limited ? "true" : "false")
			    << ",\n    \"studio\": " << thread_json (t.studio)
			    << ",\n    \"yabridge\": " << thread_json (t.bridge) << "\n  }";
		}
		out << "\n}";
		return out.str ();
	}
};

std::string
limit_text (const Limits& pair, bool memory)
{
	if (!pair) {
		return "нет данных";
	}
	auto value = [memory] (rlim_t n) -> std::string {
		if (n == RLIM_INFINITY) {
			return "без ограничения";
		}
		if (memory && n >= 1048576 && n % 1048576 == 0) {
			return std::to_string (n / 1048576) + " МиБ";
		}
		return std::to_string (n) + (memory ? " байт" : "");
	};
	return value (pair->rlim_cur) + " / " + value (pair->rlim_max);
}

struct Section {
	std::string title;
	std::string body;
	bool table = false;
};

std::string
thread_summary (const ThreadSnapshot& snapshot)
{
	auto range = [] (const char* policy, const PolicyRange& r) {
		std::string text = std::string (policy) + " × " + std::to_string (r.count);
		if (r.count) {
			text += " (" + std::to_string (r.low);
			if (r.low != r.high) text += "–" + std::to_string (r.high);
			text += ")";
		}
		return text;
	};
	auto row = [&] (const ThreadCounts& t) {
		auto text = range ("OTHER", t.other) + "  ·  " + range ("RR", t.rr) + "  ·  " + range ("FIFO", t.fifo);
		if (t.remaining) text += "  ·  прочие × " + std::to_string (t.remaining);
		return text;
	};
	std::string text = snapshot.studio.processes ? "Studio — " + row (snapshot.studio) : "Studio — нет данных";
	if (snapshot.bridge.processes) {
		text += "\nyabridge (" + std::to_string (snapshot.bridge.processes) + " проц.) — " + row (snapshot.bridge);
	} else {
		text += "\nДочерние хосты yabridge не подтверждены.";
	}
	if (snapshot.incomplete || snapshot.limited) {
		text += snapshot.limited ? "\nСнимок неполный. Достигнут предел проверки." : "\nСнимок неполный. Часть данных недоступна.";
	}
	return text + "\nПосле × указано число потоков, в скобках — приоритеты. Поток проверки исключён. "
	              "Хосты, утратившие связь с родительским процессом, не видны. "
	              "По этим числам нельзя подтвердить режим RT конкретного потока DSP.";
}

std::vector<Section>
summary (const Report& report)
{
	const auto& s = report.data;
	std::vector<Section> sections;
	std::string audio = s.rate ? number (s.rate, -1) + " Гц" : "Частота неизвестна";
	audio += s.frames ? "  ·  Кадров в блоке — " + std::to_string (s.frames) : "  ·  Размер блока неизвестен";
	if (s.rate && s.frames) {
		audio += "  ·  " + number (s.period (s.frames), 3) + " мкс";
	}
	sections.push_back ({ audio, "За время одного блока движку нужно обработать звук. Меньший блок оставляет меньше времени. 1000 мкс = 1 мс. "
	                             "Полная задержка записи и воспроизведения здесь не измеряется." });
	sections.push_back ({ "Потоки при открытии", s.threads ? thread_summary (*s.threads) : "Собираются данные о потоках…" });

	std::string advice;
	for (auto const& issue : report.issues) {
		advice += "• " + issue.text + "\n";
	}
	if (!s.sys_nice || !s.ipc_lock) {
		advice += "• Не все дополнительные права удалось проверить. Оценка по лимитам предварительная.\n";
	}
	if (advice.empty ()) {
		advice = "По проверенным условиям предупреждений нет. Это не гарантирует работу без пропусков.";
	} else {
		advice.pop_back ();
	}
	sections.push_back ({ "На что обратить внимание", advice });

	if (s.rate) {
		std::ostringstream table;
		table.imbue (std::locale::classic ());
		table << "Кадры          Время, мкс";
		for (auto n : report.blocks) {
			table << '\n' << std::setw (6) << n << std::setw (19) << number (s.period (n), 3);
			if (n == s.frames) {
				table << "  ← текущий";
			}
		}
		sections.push_back ({ "Время на блок при этой частоте", table.str (), true });
	} else {
		sections.push_back ({ "Время на блок", "Для расчёта нужна частота дискретизации. Откройте окно снова, когда она будет известна." });
	}

	std::string info = "Приоритет реального времени (rtprio) — " + limit_text (s.rtprio, false)
	                   + "\nЗакрепление памяти (memlock) — " + limit_text (s.memlock, true)
	                   + "\nВ каждой паре сначала указан действующий лимит, затем верхняя граница. Закреплённая память остаётся в ОЗУ.";
	if (s.fifo (0) >= 0) {
		info += "\nОриентир FIFO для ALSA по умолчанию — " + std::to_string (s.fifo (0))
		        + " для основного потока и " + std::to_string (s.fifo (2)) + " для обработки.";
	}
	if (s.sys_nice.value_or (false) || s.ipc_lock.value_or (false)) {
		info += "\nПри оценке учтены дополнительные права";
		if (s.sys_nice.value_or (false)) info += " CAP_SYS_NICE";
		if (s.ipc_lock.value_or (false)) info += " CAP_IPC_LOCK";
		info += ".";
	}
	sections.push_back ({ "Лимиты процесса DAW Lab", info });
	std::string scope = "Планирование потока окна — ";
	scope += s.scheduler >= 0 ? policy_name (s.scheduler) : "нет данных";
	if (s.priority >= 0) {
		scope += ", приоритет " + std::to_string (s.priority);
	}
	scope += ". Поддержка размеров блока устройством не проверялась. "
	         "Снимок сделан при открытии. В JSON нет имён, путей и данных проекта.";
	sections.push_back ({ "Что проверено", scope });
	return sections;
}

void
fill_page (Gtk::TextView* view, const std::vector<Section>& sections)
{
	auto buffer = view->get_buffer ();
	buffer->set_text ("");
	auto heading = buffer->create_tag ();
	heading->property_weight () = Pango::WEIGHT_BOLD;
	heading->property_scale () = 1.12;
	heading->property_pixels_above_lines () = 10;
	auto mono = buffer->create_tag ();
	mono->property_family () = "monospace";
	for (auto const& part : sections) {
		if (!part.title.empty ()) {
			buffer->insert_with_tag (buffer->end (), part.title + "\n", heading);
		}
		if (part.table) {
			buffer->insert_with_tag (buffer->end (), part.body + "\n", mono);
		} else {
			buffer->insert (buffer->end (), part.body + "\n");
		}
	}
	buffer->place_cursor (buffer->begin ());
}

Gtk::TextView*
page (Gtk::Notebook& tabs, const char* title, const std::vector<Section>& sections)
{
	auto* scroll = Gtk::manage (new Gtk::ScrolledWindow ());
	auto* view = Gtk::manage (new Gtk::TextView ());
	scroll->set_policy (Gtk::POLICY_AUTOMATIC, Gtk::POLICY_AUTOMATIC);
	view->set_editable (false);
	view->set_accepts_tab (false);
	view->set_wrap_mode (Gtk::WRAP_WORD_CHAR);
	view->set_left_margin (12);
	view->set_right_margin (12);
	view->set_pixels_above_lines (3);
	fill_page (view, sections);
	scroll->add (*view);
	tabs.append_page (*scroll, title, true);
	return view;
}

} // namespace
#endif

void
show_rt_inspector (Gtk::Window& parent, double sample_rate, unsigned block_size)
{
#if defined(__linux__)
	Report report (capture (sample_rate, block_size));
	std::string json;
	Gtk::Dialog dialog ("Звук и работа в реальном времени", parent, true);
	dialog.set_default_size (640, 560);
	Gtk::Notebook tabs;
	auto* overview = page (tabs, "_Сводка", summary (report));
	auto* detail = page (tabs, "_Отчёт JSON", { { "", "Собираются данные о потоках…" } });
	dialog.get_vbox ()->set_border_width (8);
	dialog.get_vbox ()->pack_start (tabs);
	Gtk::Button copy ("_Копировать JSON", true);
	copy.set_sensitive (false);
	copy.signal_clicked ().connect ([&copy, &json] {
		auto clipboard = Gtk::Clipboard::get ();
		if (clipboard) {
			clipboard->set_text (json);
			copy.set_label ("С_копировано");
		} else {
			copy.set_label ("_Буфер недоступен");
		}
	});
	dialog.get_action_area ()->pack_start (copy, Gtk::PACK_SHRINK);
	dialog.get_action_area ()->set_child_secondary (copy);
	dialog.add_button ("_Закрыть", Gtk::RESPONSE_CLOSE);
	dialog.set_default_response (Gtk::RESPONSE_CLOSE);
	dialog.show_all_children ();
	auto done = std::make_shared<OnThreads> ([&] (const ThreadSnapshot& snapshot) {
		report.data.threads = snapshot;
		json = report.json ();
		fill_page (overview, summary (report));
		fill_page (detail, { { "", json, true } });
		copy.set_sensitive (true);
	});
	auto* cancel = g_cancellable_new ();
	begin_snapshot (cancel, done);
	dialog.run ();
	done.reset ();
	g_cancellable_cancel (cancel);
	g_object_unref (cancel);
#else
	Gtk::MessageDialog dialog (parent, "Проверка лимитов доступна в Linux.", false, Gtk::MESSAGE_INFO, Gtk::BUTTONS_CLOSE, true);
	dialog.run ();
#endif
}

} // namespace DAWLab
