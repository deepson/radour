// SPDX-License-Identifier: GPL-3.0-or-later
// Direct calls to the MCP cue implementation. No HTTP server or GTK display.
#include <algorithm>
#include <atomic>
#include <cstdio>
#include <ctime>
#include <exception>
#include <fstream>
#include <glib.h>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/session.h"
#include "mcp_cues.h"
#include "pbd/xml++.h"
#include "test_ui.h"

#undef NDEBUG
#include <cassert>

namespace {
using namespace ARDOUR;
using namespace ArdourSurface;

struct Row {
	gint64 wall = 0, worker = 0, owner = 0, owner_cpu = 0, longest = 0;
	unsigned dispatches = 0;
	long rss = 0, peak = 0;
};

gint64 cpu_us ()
{
	timespec t {};
	assert (clock_gettime (CLOCK_THREAD_CPUTIME_ID, &t) == 0);
	return t.tv_sec * 1000000LL + t.tv_nsec / 1000;
}

void memory (Row& row)
{
	std::ifstream status ("/proc/self/status");
	std::string line;
	while (std::getline (status, line)) {
		if (std::sscanf (line.c_str (), "VmRSS: %ld", &row.rss) == 1) continue;
		if (std::sscanf (line.c_str (), "VmHWM: %ld", &row.peak) == 1) continue;
	}
	assert (row.rss > 0 && row.peak >= row.rss);
}

std::string stamp (int s)
{
	char text[32];
	std::snprintf (text, sizeof text, "%d:%02d:%02d.00", s / 3600, s / 60 % 60, s % 60);
	return text;
}

size_t install (Session& session, const std::string& id, int count, bool pad, const std::string& suffix)
{
	auto* xml = new XMLNode ("DAWLabSubtitles");
	xml->set_property ("version", 1);
	xml->set_property ("source", "synthetic.ass");
	auto* track = xml->add_child ("Track");
	track->set_property ("id", id);
	track->set_property ("pattern", "^Лена$");
	track->set_property ("lead-ms", 500);
	// Generate directly into XML chunks to avoid retaining a second document
	// in the baseline RSS. Comments pad the small case without adding cues.
	constexpr size_t block = 192 * 1024, limit = 32 * 1024 * 1024;
	size_t bytes = 0;
	std::string chunk;
	auto flush = [&] {
		auto* data = g_base64_encode (reinterpret_cast<const guchar*> (chunk.data ()), chunk.size ());
		xml->add_child ("Chunk")->add_content (data);
		g_free (data);
		chunk.clear ();
	};
	auto append = [&] (const std::string& s) {
		for (size_t pos = 0; pos < s.size ();) {
			auto n = std::min (s.size () - pos, block - chunk.size ());
			chunk.append (s, pos, n);
			bytes += n;
			pos += n;
			if (chunk.size () == block) flush ();
		}
	};
	append ("[Events]\nFormat: Start, End, Name, Text\n");
	for (int i = 0; i < count; ++i) {
		append ("Dialogue: " + stamp (i + 2) + "," + stamp (i + 4)
		        + (i % 2 ? ",Лена," : ",Борис,") + std::to_string (i) + suffix + "\n");
	}
	assert (bytes <= limit);
	const std::string comment = ";" + std::string (4094, 'x') + "\n";
	while (pad && bytes < limit) append (comment.substr (0, limit - bytes));
	if (!chunk.empty ()) flush ();
	session.add_extra_xml (*xml);
	return bytes;
}

// Split the normal GLib iteration at dispatch to exclude polling time. This
// measures all callbacks in the context during each request, not just memcpy.
void dispatch (std::atomic<int>& active, std::vector<Row>& rows)
{
	auto* context = g_main_context_default ();
	assert (g_main_context_acquire (context));
	std::vector<GPollFD> fds (16);
	while (active.load () != -2) {
		int priority, timeout, n;
		g_main_context_prepare (context, &priority);
		while ((n = g_main_context_query (context, priority, &timeout, fds.data (), fds.size ())) > int (fds.size ())) {
			fds.resize (n);
		}
		timeout = timeout < 0 ? 100 : std::min (timeout, 100);
		if (g_poll (fds.data (), n, timeout) < 0 ||
		    !g_main_context_check (context, priority, fds.data (), n)) continue;
		int index = active.load ();
		const auto start = g_get_monotonic_time ();
		const auto cpu = cpu_us ();
		g_main_context_dispatch (context);
		if (index >= 0) {
			auto& row = rows[index];
			const auto duration = g_get_monotonic_time () - start;
			row.owner_cpu += cpu_us () - cpu;
			row.owner += duration;
			row.longest = std::max (row.longest, duration);
			++row.dispatches;
		}
	}
	g_main_context_release (context);
}

void measure (Session& session, TestUI& ui, const std::string& mode, int pages)
{
	auto tracks = session.new_audio_track (1, 2, nullptr, 1, "Лена", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	const auto id = tracks.front ()->id ().to_s ();
	session.config.set_auto_play (false);
	const int count = mode == "dense" ? 100000 : 12000;
	const std::string suffix = mode == "dense" ? std::string (240, 'x') : " — Пробная реплика";
	const auto bytes = install (session, id, count, mode != "compact", suffix);
	std::atomic<bool> running {true};
	MCPCues live (session, &ui, running);
	std::atomic<int> active {-1}; // -1 outside query, -2 finished
	std::vector<Row> rows (pages + 1);
	Row baseline;
	memory (baseline);
	std::exception_ptr error;
	std::thread client ([&] {
		try {
			CueQuery q;
			q.track = id;
			q.limit = 100;
			std::string first;
			for (int i = 0; i <= pages; ++i) {
				auto& row = rows[i];
				const bool locate = i == pages;
				q.offset = locate ? 0 : i * q.limit;
				if (locate) q.cue_id = first;
				const auto cpu = cpu_us ();
				const auto start = g_get_monotonic_time ();
				active = i;
				auto page = live.query (q);
				active = -1;
				row.wall = g_get_monotonic_time () - start;
				row.worker = cpu_us () - cpu;
				memory (row);
				assert (!page.snapshot_only && page.version.size () == 64);
				if (!i) {
					q.if_version = page.version;
					first = page.rows.at (0).id;
				}
				assert (page.version == q.if_version);
				if (locate) {
					assert (page.target_sample == 120000 && page.rows.at (0).id == first);
				} else {
					assert (page.count == size_t (count / 2) && page.rows.size () == q.limit);
					for (size_t k = 0; k < q.limit; ++k) {
						assert (page.rows[k].text == std::to_string (2 * (q.offset + k) + 1) + suffix);
					}
				}
			}
		} catch (...) {
			error = std::current_exception ();
		}
		active = -2;
		g_main_context_wakeup (g_main_context_default ());
	});
	dispatch (active, rows);
	client.join ();
	if (error) std::rethrow_exception (error);
	assert (live.parse_count () == 1 && live.filter_count () == 1);
	for (int i = 0; i <= pages; ++i) {
		auto const& r = rows[i];
		assert (r.dispatches >= 1u);
		std::cout << "PAGE " << count << ' ' << bytes << ' ' << i << ' '
		          << r.wall << ' ' << r.worker << ' ' << r.owner << ' ' << r.owner_cpu << ' '
		          << r.dispatches << ' ' << r.longest << ' ' << baseline.rss << ' ' << baseline.peak
		          << ' ' << r.rss << ' ' << r.peak << '\n';
	}
}
} // namespace

int main (int argc, char** argv)
{
	using namespace ARDOUR;
	assert (argc == 4 && ARDOUR::init (true, ""));
	const int pages = std::stoi (argv[3]);
	assert (pages >= 2 && pages <= 60);
	Temporal::reset ();
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "MCP pages", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, std::string (argv[1]) + "/Pages", "Pages", &profile);
			measure (session, ui, argv[2], pages);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
}
