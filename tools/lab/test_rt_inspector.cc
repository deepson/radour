// SPDX-License-Identifier: GPL-3.0-or-later
// Exercise the exact snapshot and report model. No GTK initialization.
#include "../../gtk2_ardour/lab_rt_inspector.cc"

#include <cassert>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <type_traits>

#ifdef NDEBUG
#error RT inspector tests require active assertions
#endif

using namespace DAWLab;
namespace fs = std::filesystem;

static std::string
fake_stat (unsigned id, unsigned parent, unsigned policy, unsigned priority, unsigned start = 10)
{
	std::string line = std::to_string (id) + " (private ) task\nname) S";
	for (unsigned i = 4; i <= 52; ++i) {
		line += " " + std::to_string (i == 4 ? parent : i == 22 ? start : i == 40 ? priority : i == 41 ? policy : 0);
	}
	return line + "\n";
}

static void
fake_task (unsigned pid, unsigned tid, unsigned parent, unsigned policy, unsigned priority, std::string children = "")
{
	const fs::path dir = fs::path ("fake") / std::to_string (pid);
	const auto task = dir / "task" / std::to_string (tid);
	fs::create_directories (task);
	const auto stat = fake_stat (tid, parent, policy, priority);
	std::ofstream (task / "stat") << stat;
	std::ofstream (task / "children") << children;
	if (tid == pid) std::ofstream (dir / "stat") << stat;
}

static void
fake_host (unsigned pid, unsigned parent, unsigned priority)
{
	const fs::path dir = fs::path ("fake") / std::to_string (pid);
	fake_task (pid, pid, parent, SCHED_RR, priority);
	fs::create_symlink ("/private/wine64-preloader", dir / "exe");
	std::ofstream (dir / "maps") << "1234-5678 r-xp 00000000 00:01 123 /private/yabridge-host.exe.so\n";
}

static ThreadSnapshot
synthetic_threads ()
{
	TaskStat stat;
	assert (parse_stat (fake_stat (1, 0, 0, 0), 1, stat));
	assert (!parse_stat (fake_stat (1, 0, 0, 0), 2, stat));
	assert (!parse_stat (fake_stat (1, 0, 1, 0), 1, stat));
	assert (!parse_stat (fake_stat (1, 0, 0, 1), 1, stat));
	assert (!parse_stat ("1 (bad) S 0 0", 1, stat));
	assert (fs::create_directory ("fake"));
	fake_task (100, 100, 99, SCHED_OTHER, 0, "200 300 700 ");
	fake_task (100, 101, 99, SCHED_FIFO, 78);
	fake_task (100, 102, 99, SCHED_FIFO, 80);
	fake_task (100, 103, 99, SCHED_RR, 73);
	fake_task (100, 104, 99, SCHED_OTHER, 0); // inspector itself
	fake_task (100, 105, 99, SCHED_BATCH, 0);
	fake_host (200, 100, 66);
	fake_task (200, 201, 100, SCHED_RR, 60);
	fake_task (200, 202, 100, SCHED_OTHER, 0);
	fake_task (300, 300, 100, SCHED_OTHER, 0, "400 ");
	fs::create_symlink ("/private/relay", "fake/300/exe");
	fake_host (400, 300, 67);
	// A mapped module spanning two read buffers still has to be recognized.
	std::ofstream ("fake/400/maps") << std::string (8143, 'x') << "\n"
	                              << "1234-5678 r-xp 00000000 00:01 123 /private/yabridge-host.exe.so\n";
	fake_task (400, 401, 300, SCHED_FIFO, 74);
	fake_host (500, 100, 90); // not listed by any task, must never be counted
	fake_host (600, 999, 99); // stale parent
	fake_host (700, 100, 91);
	std::ofstream ("fake/700/maps") << "1234-5678 r-xp 00000000 00:01 1 /private/not-yabridge-host.exe.so\n";
	ProcFd root (AT_FDCWD, "fake");
	auto capture = [&] () { return inspect_threads (root.fd, 100, 104, nullptr); };
	auto ok = capture ();
	assert (!ok.incomplete && !ok.limited && ok.studio.processes == 1 && ok.bridge.processes == 2);
	assert (ok.studio.other.count == 1 && ok.studio.fifo.count == 2 && ok.studio.rr.count == 1);
	assert (ok.bridge.rr.count == 3 && ok.bridge.rr.low == 60 && ok.bridge.rr.high == 67);
	assert (thread_summary (ok).find ("78–80") != std::string::npos);
	std::ofstream ("fake/100/task/101/children") << "600 ";
	auto stale = capture ();
	assert (stale.incomplete && stale.bridge.processes == 2);
	std::ofstream ("fake/100/task/101/children") << "../500";
	assert (capture ().incomplete);
	std::ofstream ("fake/100/task/101/children") << "200 ";
	auto duplicate = capture ();
	assert (duplicate.incomplete && duplicate.bridge.processes == 2);
	fs::create_directory_symlink ("500", "fake/650");
	std::ofstream ("fake/100/task/101/children") << "650 ";
	auto link = capture ();
	assert (link.incomplete && link.bridge.processes == 2);
	std::ofstream ("fake/100/task/101/children") << "";
	std::ofstream ("fake/700/maps") << std::string (17000, 'x');
	auto long_line = capture ();
	assert (long_line.limited && long_line.bridge.processes == 2);
	std::ofstream ("fake/700/maps") << "1234-5678 r--p 00000000 00:01 1 /private/yabridge-host.exe.so\n";
	assert (capture ().bridge.processes == 2);
	std::ofstream ("fake/400/task/400/children") << "800 ";
	fake_host (800, 400, 75);
	std::ofstream ("fake/800/task/800/children") << "900 ";
	fake_host (900, 800, 76);
	auto deep = capture ();
	assert (deep.limited && deep.bridge.processes == 3);
	std::ofstream ("fake/200/stat") << fake_stat (200, 100, SCHED_RR, 66, 5);
	auto reused = capture ();
	assert (reused.incomplete && reused.bridge.processes == 2);
	auto* cancel = g_cancellable_new ();
	g_cancellable_cancel (cancel);
	auto cancelled = inspect_threads (root.fd, 100, 104, cancel);
	assert (cancelled.limited && !cancelled.studio.processes);
	g_object_unref (cancel);
	return ok;
}

struct Comma : std::numpunct<char> {
	char do_decimal_point () const override { return ','; }
	char do_thousands_sep () const override { return '.'; }
	std::string do_grouping () const override { return "\3"; }
};

static void
emit (const Snapshot& s)
{
	Report report (s);
	auto parts = summary (report);
	const bool has_table = std::any_of (parts.begin (), parts.end (), [] (const Section& part) { return part.table; });
	assert (has_table == (s.rate > 0));
	assert ((parts.front ().title.find ("мкс") != std::string::npos) == (s.rate > 0 && s.frames > 0));
	assert (report.json () == report.json ());
	std::cout << report.json () << '\x1e';
}

int
main ()
{
	using Entry = void (*) (Gtk::Window&, double, unsigned);
	static_assert (std::is_same_v<decltype (&show_rt_inspector), Entry>);
	std::locale::global (std::locale (std::locale::classic (), new Comma));
	auto actual = capture (48000, 128);
	emit (actual);
	for (double rate : { 0., -1., std::numeric_limits<double>::quiet_NaN (),
	                     std::numeric_limits<double>::infinity (), 2147483648. }) {
		auto unknown = capture (rate, 64);
		assert (!unknown.rate);
		assert (Report (unknown).json ().find ("\"period_us\": null") != std::string::npos);
	}

	Snapshot s;
	emit (s);
	s.fifo_min = 1;
	s.fifo_max = 99;
	s.scheduler = SCHED_FIFO | SCHED_RESET_ON_FORK;
	s.priority = 42;
	s.sys_nice = s.ipc_lock = false;
	s.rtprio = rlimit { 79, 99 };
	s.memlock = rlimit { 749, RLIM_INFINITY };
	s.ram = 1000;
	s.rate = 48000;
	s.frames = 48;
	emit (s);
	s.rtprio->rlim_cur = 80;
	s.memlock->rlim_cur = 750;
	s.rate = 44100;
	s.frames = 131;
	emit (s);
	s.rtprio->rlim_cur = s.memlock->rlim_cur = 0;
	s.sys_nice = s.ipc_lock = true;
	s.rate = 96000;
	s.frames = 32;
	emit (s);
	s.sys_nice = s.ipc_lock = false;
	s.rtprio = s.memlock = rlimit { RLIM_INFINITY, RLIM_INFINITY };
	s.rate = 48000;
	s.frames = 1024;
	emit (s);
	s.rate = 48000.5;
	s.frames = 0;
	emit (s);
	s.rate = 0;
	s.frames = 64;
	emit (s);
	s.rate = 192000;
	s.frames = 4096;
	s.ram = 0;
	s.memlock = rlimit { 1048576, 1048576 };
	emit (s);

	s.ram = UINT64_MAX;
	s.memlock->rlim_cur = s.ram - s.ram / 4;
	assert (warnings (s).empty ());
	--s.memlock->rlim_cur;
	assert (warnings (s).size () == 1);
	s.fifo_max = 10;
	assert (s.fifo (0) == 1 && s.fifo (2) == 1);
	assert (limit_text (rlimit { 0, RLIM_INFINITY }, false) == "0 / без ограничения");
	assert (limit_text (rlimit { 1048576, 1048577 }, true) == "1 МиБ / 1048577 байт");

	s.threads = synthetic_threads ();
	emit (s);
	auto* early_close = g_cancellable_new ();
	auto expired = std::make_shared<OnThreads> ([] (const ThreadSnapshot&) { assert (false); });
	begin_snapshot (early_close, expired);
	expired.reset ();
	g_cancellable_cancel (early_close);
	g_object_unref (early_close);
	// Execute the same background job and main-context delivery without GTK.
	auto* cancel = g_cancellable_new ();
	auto done = std::make_shared<OnThreads> ([&] (const ThreadSnapshot& threads) { actual.threads = threads; });
	begin_snapshot (cancel, done);
	while (!actual.threads) g_main_context_iteration (nullptr, true);
	g_object_unref (cancel);
	assert (actual.threads->studio.processes == 1 && !actual.threads->bridge.processes);
	assert (actual.threads->studio.other.count + actual.threads->studio.fifo.count +
	        actual.threads->studio.rr.count + actual.threads->studio.remaining > 0);
	emit (actual);
}
