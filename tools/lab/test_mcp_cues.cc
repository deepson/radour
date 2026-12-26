/* SPDX-License-Identifier: GPL-3.0-or-later
 * After building libardour and daw-cues, run python3 tools/lab/test_mcp_cues.py.
 */
#include <chrono>
#include <future>
#include <iostream>
#include <thread>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/session.h"
#include "mcp_cues.h"
#include "test_ui.h"

#ifdef HAVE_WEBSOCKETS
/* Exercise the private session dispatcher without opening a listening socket. */
#include "mcp_http_server.cc"
#endif

/* Keep Waf's NDEBUG setting for ABI-sensitive Ardour headers. */
#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
using namespace ArdourSurface;
using namespace std::chrono_literals;

/* As in luasession, call_slot cannot move work onto the session owner. */
struct InlineLoop : PBD::EventLoop {
	InlineLoop () : EventLoop ("lua") {}
	bool call_slot (InvalidationRecord*, const std::function<void ()>&) override
	{
		assert (false);
		return false;
	}
	PBD::RWLock& slot_invalidation_rwlock () override { return lock; }
	PBD::RWLock lock;
};

static void
install (Session& session, const std::string& track, const std::string& text)
{
	auto* xml = new XMLNode ("DAWLabSubtitles");
	xml->set_property ("source", "/path/never/open.ass");
	xml->set_property ("lead-ms", 500);
	xml->set_property ("offset-ms", -100);
	auto* local = xml->add_child ("Track");
	local->set_property ("id", track);
	local->set_property ("lead-ms", 3000);
	local->set_property ("offset-ms", 100);
	const size_t block = text.size () < 1024 ? 12 : 192 * 1024;
	for (size_t i = 0; i < text.size (); i += block) {
		auto* data = g_base64_encode (reinterpret_cast<const guchar*> (text.data () + i), std::min (block, text.size () - i));
		xml->add_child ("Chunk")->add_content (data);
		g_free (data);
	}
	session.add_extra_xml (*xml);
}

static CuePage
request (const MCPCues& cues, CueQuery query = {})
{
	auto job = std::async (std::launch::async, [&] { return cues.query (query); });
	while (job.wait_for (1ms) != std::future_status::ready) {
		g_main_context_iteration (nullptr, false);
	}
	return job.get ();
}

static void
expect_stale (const MCPCues& cues, CueQuery q, std::string const& version)
{
	q.if_version = version;
	try {
		request (cues, q);
		assert (false);
	} catch (std::runtime_error const& e) {
		assert (std::string (e.what ()) == "Subtitles changed, list cues again");
	}
}

#ifdef HAVE_WEBSOCKETS
static void
exercise_cue_dispatch (const MCPCues& frozen)
{
	auto call = [&] (const pt::ptree& root, bool locate = false) {
		std::istringstream stream (handle_cue_tool (frozen, locate, root, "1"));
		pt::ptree reply;
		pt::read_json (stream, reply);
		return reply;
	};
	pt::ptree root;
	root.put ("params.arguments.limit", 1);
	auto first = call (root);
	auto version = first.get<std::string> ("result.structuredContent.version");
	assert (version == frozen.query ({}).version && version.size () == 64);
	assert (version.find_first_not_of ("0123456789abcdef") == std::string::npos);
	root.put ("params.arguments.offset", first.get<size_t> ("result.structuredContent.nextOffset"));
	root.put ("params.arguments.ifVersion", version);
	auto second = call (root);
	assert (second.get<std::string> ("result.structuredContent.version") == version);
	assert (second.get<size_t> ("result.structuredContent.offset") == 1);
	root.put ("params.arguments.ifVersion", std::string (64, '0'));
	assert (call (root).get<std::string> ("error.message") == "Subtitles changed, list cues again");
	for (auto const& bad : {std::string (), std::string (63, 'a'), std::string (65, 'f'), std::string (64, 'A'), std::string (64, 'g')}) {
		root.clear ();
		root.put ("params.arguments.ifVersion", bad);
		assert (call (root).get<int> ("error.code") == -32602);
		root.put ("params.arguments.cueId", "unknown");
		assert (call (root, true).get<int> ("error.code") == -32602);
	}
	std::cout << "PASS  MCP cue version wire format, paging and invalid preconditions\n";
}

static void
exercise_session_dispatch (Session& session, TestUI& ui)
{
	std::atomic<bool> running {true};
	const auto owner = std::this_thread::get_id ();
	PBD::ScopedConnection saving;
	unsigned saves = 0;
	session.SessionSaveUnderway.connect_same_thread (saving, [&] {
		assert (std::this_thread::get_id () == owner);
		++saves;
	});

	pt::ptree root;
	std::string tool = "session/save";
	auto submit = [&] {
		return std::async (std::launch::async, [&] {
			return handle_session_tool (session, &ui, running, tool, root, "1");
		});
	};
	auto save = [&] {
		auto job = submit ();
		while (job.wait_for (1ms) != std::future_status::ready) {
			g_main_context_iteration (nullptr, false);
		}
		return job.get ();
	};
	assert (save ().find ("\"saved\":true") != std::string::npos && saves == 1);
	session.set_deletion_in_progress ();
	assert (save ().find ("Session is closing") != std::string::npos);
	session.clear_deletion_in_progress ();

	bool nested = false;
	auto enter_nested_loop = [&] {
		assert (save ().find ("nested event loop") != std::string::npos);
		nested = true;
		return false;
	};
	Glib::signal_idle ().connect (enter_nested_loop);
	while (!nested) g_main_context_iteration (nullptr, true);

	/* No owner dispatch during join. A cancelled save must never be replayed. */
	auto pending = submit ();
	assert (pending.wait_for (20ms) == std::future_status::timeout);
	running.store (false);
	assert (pending.wait_for (300ms) == std::future_status::ready);
	assert (pending.get ().find ("\"error\"") != std::string::npos);
	running.store (true);
	assert (save ().find ("\"saved\":true") != std::string::npos && saves == 2);

	InlineLoop lua;
	assert (handle_session_tool (session, &lua, running, "session/get_info", root, "1").find ("\"result\"") != std::string::npos);
	std::cout << "PASS  MCP session owner, nested loop, close and cancellation\n";

	/* Invalid switches must not begin a save, including in release builds. */
	const std::string original = session.snap_name ();
	root.put ("params.arguments.switchToSnapshot", true);
	assert (save ().find ("-32602") != std::string::npos);
	root.put ("params.arguments.snapshotName", "");
	assert (save ().find ("-32602") != std::string::npos);
	root.put ("params.arguments.snapshotName", original);
	assert (save ().find ("-32602") != std::string::npos);
	assert (session.snap_name () == original && saves == 2);
	root.put ("params.arguments.snapshotName", "Snapshot");
	assert (save ().find ("\"saved\":true") != std::string::npos);
	assert (session.snap_name () == "Snapshot" && saves == 3);

	tool = "session/quick_snapshot";
	assert (save ().find ("\"result\"") != std::string::npos);
	const std::string first = session.snap_name ();
	const unsigned before = saves;
	const auto second = save ();
	if (second.find ("-32602") != std::string::npos) {
		assert (session.snap_name () == first && saves == before);
	} else {
		/* The clock may have advanced to the next second. */
		assert (second.find ("\"result\"") != std::string::npos && session.snap_name () != first);
	}
	std::cout << "PASS  MCP save and quick snapshot switch checks\n";
}
#endif

static void
exercise_cache (Session& session, TestUI& ui, const std::string& id)
{
	std::atomic<bool> running {true};
	MCPCues live (session, &ui, running);
	std::string bytes = "[Events]\nFormat: Start, End, Name, Text\n";
	for (int i = 0; i < 12000; ++i) {
		bytes += std::string ("Dialogue: 0:00:02.30,0:00:05.00,") + (i % 2 ? "Лена," : "Борис,") + std::to_string (i) + "\n";
	}
	/* No revision or document-id, as in older sessions. */
	install (session, id, bytes);
	auto* xml = session.extra_xml ("DAWLabSubtitles");
	assert (xml->children ("Chunk").size () > 1);
	xml->set_property ("pattern", "^Лена$");
	CueQuery q;
	q.limit = 100;
	auto first = request (live, q);
	assert (first.count == 6000 && first.rows.front ().text == "1");
	q.if_version = first.version;
	for (q.offset = 100; q.offset < 6000; q.offset += 100) {
		auto page = request (live, q);
		assert (page.version == first.version && page.rows.size () == 100);
		assert (page.rows.front ().text == std::to_string (q.offset * 2 + 1));
	}
	assert (live.parse_count () == 1 && live.filter_count () == 1);
	std::cout << "PASS  12000 cues, 60 pages, " << live.parse_count () << " parse, " << live.filter_count () << " filter\n";

	/* Timing, filter and scope changes should invalidate the right keys.
	 * Moving only the lead does not require matching the actors again. */
	q.offset = 0;
	xml->set_property ("lead-ms", 750);
	expect_stale (live, q, first.version);
	auto timing = request (live);
	assert (timing.rows.front ().locate_ms == 1450 && live.filter_count () == 1);
	xml->set_property ("pattern", "^Борис$");
	expect_stale (live, q, timing.version);
	auto other = request (live);
	assert (other.rows.front ().text == "0" && live.parse_count () == 1 && live.filter_count () == 2);
	xml->set_property ("offset-ms", -5000);
	assert (request (live).count == 0);
	xml->set_property ("offset-ms", -100);
	assert (request (live).version == other.version);
	assert (live.filter_count () == 4); // no unbounded per-pattern map
	xml->set_property ("document-id", "unchanged");
	xml->set_property ("revision", "unchanged");
	auto before = request (live);
	assert (live.parse_count () == 1);

	/* Change just the last block, keeping its length, object address and
	 * XML attributes. A previously returned ID must no longer work. */
	auto* last = xml->children ("Chunk").back ();
	auto& encoded = last->child_content ();
	gsize length = 0;
	auto* part = g_base64_decode (encoded.c_str (), &length);
	assert (length > 2 && part[length - 2] == '9');
	part[length - 2] = '8';
	auto* revised = g_base64_encode (part, length);
	last->children ().front ()->set_content (revised);
	g_free (revised);
	g_free (part);
	expect_stale (live, q, before.version);
	auto changed = request (live);
	assert (changed.version != before.version && live.parse_count () == 2);
	assert (changed.rows.front ().id != before.rows.front ().id);
	CueQuery jump;
	jump.cue_id = before.rows.front ().id;
	expect_stale (live, jump, before.version);
	install (session, id, bytes);
	assert (request (live).count == 12000 && live.parse_count () == 3); // previous document was evicted

	/* Interrupt between owner callbacks. The filter counter witnesses the
	 * first completed snapshot. No second dispatch until we change state.
	 * This must also work for clients without an explicit version. */
	jump.cue_id = request (live).rows.front ().id;
	for (bool stop : {false, true}) {
		auto* current = session.extra_xml ("DAWLabSubtitles");
		current->set_property ("pattern", stop ? "^Б" : "^Борис$");
		auto const before_filter = live.filter_count ();
		auto pending = std::async (std::launch::async, [&] { return live.query (jump); });
		auto deadline = std::chrono::steady_clock::now () + 1s;
		while (live.filter_count () == before_filter && std::chrono::steady_clock::now () < deadline) {
			g_main_context_iteration (nullptr, false);
			std::this_thread::sleep_for (2ms);
		}
		assert (live.filter_count () == before_filter + 1);
		if (stop) {
			running.store (false);
			assert (pending.wait_for (500ms) == std::future_status::ready);
		} else {
			current->set_property ("lead-ms", 999);
			while (pending.wait_for (1ms) != std::future_status::ready) {
				g_main_context_iteration (nullptr, false);
			}
		}
		try {
			pending.get ();
			assert (false);
		} catch (std::runtime_error const& e) {
			std::string error (e.what ());
			if (stop) {
				assert (error == "MCP is stopping" || error == "Session owner did not respond");
			} else {
				assert (error == "Subtitles changed, list cues again");
			}
		}
		g_main_context_iteration (nullptr, false);
	}
	std::cout << "PASS  MCP locate recheck and cancellation between owner callbacks\n";
}

static void
exercise_activations (Session& session, TestUI& ui, InlineLoop& lua,
                      const MCPCues& live, const MCPCues& headless)
{
	/* Reactivate against the very same session. No change of path, XML,
	 * settings, transport or track IDs can explain a token mismatch. */
	std::atomic<bool> running {true};
	MCPCues desktop (session, &ui, running);
	MCPCues snapshot (session, &lua, running);
	for (bool frozen : {false, true}) {
		auto const& first = frozen ? headless : live;
		auto const& second = frozen ? snapshot : desktop;
		for (bool active : {false, true}) {
			CueQuery q;
			q.limit = 1;
			q.active_only = active;
			auto a = request (first, q);
			auto b = request (second, q);
			assert (a.snapshot_only == frozen && b.snapshot_only == frozen);
			assert (a.count == (active ? 2u : 3u) && a.count == b.count);
			q.offset = 1;
			expect_stale (second, q, a.version);
			expect_stale (first, q, b.version);
			q.if_version = a.version;
			auto next_a = request (first, q);
			q.if_version = b.version;
			auto next_b = request (second, q);
			assert (next_a.version == a.version && next_b.version == b.version);
			assert (next_a.rows.at (0).text == next_b.rows.at (0).text);
			assert (next_a.rows.at (0).id != next_b.rows.at (0).id);
		}

		/* Even a snapshot ID must not be usable on the desktop. Use the
		 * nonzero target so a leaked request would move the transport. */
		auto old = request (first);
		auto current = request (desktop);
		CueQuery jump;
		assert (old.rows.size () == 3 && current.rows.size () == 3);
		jump.cue_id = current.rows.back ().id;
		expect_stale (desktop, jump, old.version);
		jump.cue_id = old.rows.back ().id;
		assert (old.rows.back ().locate_ms == 1700);
		expect_stale (desktop, jump, old.version);
		for (auto const& version : {std::string (), current.version}) {
			jump.if_version = version;
			try {
				request (desktop, jump);
				assert (false);
			} catch (std::invalid_argument const&) {
			}
		}
	}
	auto own = request (desktop);
	CueQuery jump;
	jump.cue_id = own.rows.front ().id;
	jump.if_version = own.version;
	assert (request (desktop, jump).target_sample == 0);
	own = request (snapshot);
	jump.cue_id = own.rows.front ().id;
	jump.if_version = own.version;
	try {
		request (snapshot, jump);
		assert (false);
	} catch (std::runtime_error const& e) {
		assert (std::string (e.what ()).find ("snapshot-only") != std::string::npos);
	}
	assert (session.transport_sample () == 0 && !session.transport_rolling ());
	std::cout << "PASS  MCP cue versions and IDs isolated across desktop and Lua activations\n";
}

static void
wait_transport (Session& session, samplepos_t start, bool rolling)
{
	/* A locate publishes its new position before the disk thread has
	 * finished and the transport FSM has left WaitingForLocate. Sample
	 * between audio cycles and require the complete target state. */
	auto const deadline = std::chrono::steady_clock::now () + 2s;
	for (;;) {
		{
			PBD::Mutex::Lock lock (AudioEngine::instance ()->process_lock ());
			if (rolling ? session.transport_rolling () && session.last_transport_start () == start && session.transport_sample () > start
			            : session.transport_stopped () && !session.transport_rolling () && session.transport_sample () == start) {
				return;
			}
			if (std::chrono::steady_clock::now () >= deadline) {
				std::cerr << "Transport timeout: target=" << start << " auto-play=" << rolling
				          << " sample=" << session.transport_sample () << " locating=" << session.locate_pending ()
				          << " rolling=" << session.transport_rolling () << " start=" << session.last_transport_start () << std::endl;
				assert (false);
			}
		}
		std::this_thread::sleep_for (2ms);
	}
}

struct CueSession final : Session {
	using Session::Session;

	void wait_for_startup ()
	{
		/* The dummy backend is already processing. Buffer changes at startup
		 * queue EndRoll and other immediate work which can outlive a locate.
		 * Don't send a user command until both queues have drained. */
		auto const deadline = std::chrono::steady_clock::now () + 5s;
		for (;;) {
			{
				PBD::Mutex::Lock lock (AudioEngine::instance ()->process_lock ());
				if (pending_events.read_space () == 0 && immediate_events.empty () && transport_stopped ()) {
					return;
				}
				if (std::chrono::steady_clock::now () >= deadline) {
					std::cerr << "Startup timeout, pending=" << pending_events.read_space ()
					          << " immediate=" << immediate_events.size () << std::endl;
					assert (false);
				}
			}
			std::this_thread::sleep_for (2ms);
		}
	}
};

static void
exercise (CueSession& session, TestUI& ui)
{
	std::atomic<bool> running {true};
	MCPCues live (session, &ui, running);
	assert (!request (live).count);
	auto tracks = session.new_audio_track (1, 2, nullptr, 1, "ЛЕНА", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	auto const id = tracks.front ()->id ().to_s ();
	session.wait_for_startup ();
	/* Match ARDOUR_UI::first_idle after opening a session. The session
	 * deliberately suppresses automatic playback during initialization. */
	session.allow_auto_play (true);
	install (session, id, "[Events]\nFormat: Start, End, Name, Text\n"
	         "Dialogue: 0:00:00.00,0:00:00.03,Лена,До начала\n"
	         "Dialogue: 0:00:00.05,0:00:01.00,Лена,Первый\\Nтекст\n"
	         "Dialogue: 0:00:00.05,0:00:00.60,Борис,Второй\n"
	         "Dialogue: 0:00:02.30,0:00:05.00,Лена,Третий\n");
	session.config.set_auto_play (false);
	InlineLoop lua;
	MCPCues headless (session, &lua, running);
	exercise_activations (session, ui, lua, live, headless);
#ifdef HAVE_WEBSOCKETS
	exercise_cue_dispatch (headless);
#endif
	CueQuery q;
	q.active_only = true;
	auto page = request (live, q);
	assert (!page.snapshot_only);
	assert (page.count == 2 && page.rows[0].text == "Первый\nтекст");
	assert (page.rows[0].start_ms == 0 && page.rows[0].id != page.rows[1].id);
	CueQuery from_active;
	from_active.cue_id = page.rows.front ().id;
	from_active.if_version = page.version;
	assert (request (live, from_active).target_sample == 0);
	q.active_only = false;
	q.offset = 2;
	q.limit = 1;
	auto last = request (live, q);
	assert (last.count == 3 && last.rows.size () == 1);
	assert (last.rows.front ().locate_ms == 1700);
	CueQuery scoped;
	scoped.track = id;
	auto role = request (live, scoped);
	assert (role.count == 3 && role.rows[1].actor == "Лена");
	assert (role.rows.back ().start_ms == 2400 && role.rows.back ().locate_ms == 0);

	CueQuery jump;
	jump.cue_id = last.rows.front ().id;
	jump.if_version = last.version;
	auto dest = request (live, jump);
	assert (!dest.auto_play && dest.target_sample == 81600);
	jump.if_version.clear ();
	wait_transport (session, 81600, false);
	assert (request (live).version == last.version);
	expect_stale (live, from_active, page.version);
	assert (live.parse_count () == 1);

	/* While the host can edit routes/configuration, the service thread
	 * must only see activation-time values for every headless list. */
	assert (tracks.front ()->set_name ("Борис"));
	expect_stale (live, scoped, role.version);
	auto before_play = request (live, scoped);
	session.config.set_auto_play (true);
	expect_stale (live, scoped, before_play.version);
	auto renamed = request (live, scoped);
	assert (renamed.count == 1 && renamed.rows.front ().actor == "Борис" && renamed.auto_play);
	auto frozen = request (headless, scoped);
	assert (frozen.snapshot_only && frozen.count == 3 && !frozen.auto_play);
	assert (frozen.rows[1].actor == "Лена" && frozen.playhead_ms == 0);
	assert (headless.parse_count () == 1);
	CueQuery active;
	active.active_only = true;
	assert (request (headless, active).count == 2 && !request (live, active).count);
	MCPCues refreshed (session, nullptr, running);
	assert (request (refreshed, scoped).count == 1 && request (refreshed).auto_play);
	CueQuery blocked_jump;
	blocked_jump.cue_id = page.rows.front ().id;
	try {
		request (headless, blocked_jump);
		assert (false);
	} catch (std::runtime_error const& e) {
		assert (std::string (e.what ()).find ("snapshot-only") != std::string::npos);
	}
	assert (session.transport_sample () == 81600 && !session.transport_rolling ());
	session.config.set_auto_play (false);
	session.maybe_enable_record ();
	assert (session.get_record_enabled ());
	try {
		request (live, jump);
		assert (false);
	} catch (std::runtime_error const& e) {
		assert (std::string (e.what ()).find ("record") != std::string::npos);
	}
	session.disable_record (false, true);
	session.config.set_auto_play (true);
	jump.cue_id = page.rows.front ().id;
	auto playing = request (live, jump);
	assert (playing.auto_play && playing.target_sample == 0);
	wait_transport (session, 0, true);
	session.request_stop (false, false);
	install (session, id, "1\n00:00:10,000 --> 00:00:11,000\nДругая строка\n");
	assert (request (live).count == 1 && request (headless).count == 3);
	try {
		request (live, jump);
		assert (false);
	} catch (std::invalid_argument const&) {
	}

	/* A disabled surface must not wait for a stopped UI loop, or leave
	 * a callback to access the session when the UI resumes. */
	auto blocked = std::async (std::launch::async, [&] { return live.query ({}); });
	std::this_thread::sleep_for (20ms);
	running.store (false);
	assert (blocked.wait_for (300ms) == std::future_status::ready);
	try {
		blocked.get ();
		assert (false);
	} catch (std::runtime_error const&) {
	}
	g_main_context_iteration (nullptr, false);
	exercise_cache (session, ui, id);
}

int main (int argc, char** argv)
{
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "MCP cues", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			CueSession session (*engine, std::string (argv[1]) + "/Cues", "Cues", &profile);
#ifdef HAVE_WEBSOCKETS
			exercise_session_dispatch (session, ui);
#endif
			exercise (session, ui);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  MCP cues, live and headless XML, roles, locate, auto-play, record lock, shutdown\n";
}
