// SPDX-License-Identifier: GPL-3.0-or-later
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

#undef NDEBUG
#include <cassert>

namespace {
using namespace ARDOUR;
using namespace ArdourSurface;
using namespace std::chrono_literals;

CuePage request (const MCPCues& live, const CueQuery& q)
{
	auto job = std::async (std::launch::async, [&] { return live.query (q); });
	while (job.wait_for (1ms) != std::future_status::ready) {
		g_main_context_iteration (nullptr, false);
	}
	return job.get ();
}

void reject (const MCPCues& live, const CueQuery& q, const char* message = "Subtitles changed, list cues again")
{
	try {
		request (live, q);
		assert (false);
	} catch (const std::runtime_error& e) {
		assert (std::string (e.what ()) == message);
	}
}

std::string encode (const std::string& bytes)
{
	auto* data = g_base64_encode (reinterpret_cast<const guchar*> (bytes.data ()), bytes.size ());
	std::string result (data);
	g_free (data);
	return result;
}

void exercise (Session& session, TestUI& ui)
{
	auto tracks = session.new_audio_track (1, 2, nullptr, 1, "ЛЕНА", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	session.config.set_auto_play (false);
	CueQuery q;
	q.track = tracks.front ()->id ().to_s ();
	auto* xml = new XMLNode ("DAWLabSubtitles");
	xml->set_property ("source", "demo.ass");
	xml->set_property ("revision", "unchanged");
	xml->set_property ("document-id", "unchanged");
	auto* track = xml->add_child ("Track");
	track->set_property ("id", q.track);
	track->set_property ("lead-ms", 0);
	xml->add_child ("Chunk")->add_content (encode ("[Events]\nFormat: Start, End, Name, Text\n"
	                                              "Dialogue: 0:00:05.00,0:00:07.00,Лена,Первая\n"));
	const std::string comment = ";" + std::string (192 * 1024 - 2, 'x') + "\n";
	auto* middle = xml->add_child ("Chunk")->add_content (encode (comment));
	xml->add_child ("Chunk")->add_content (encode ("Dialogue: 0:00:08.00,0:00:10.00,Борис,Вторая\n"));
	session.add_extra_xml (*xml);
	std::atomic<bool> running {true};
	MCPCues live (session, &ui, running);
	auto page = request (live, q);
	assert (page.count == 1 && page.rows.front ().text == "Первая" && !page.rows.front ().active);
	CueQuery jump = q;
	jump.if_version = page.version;
	jump.cue_id = page.rows.front ().id;

	// Change an ignored comment in place. The visible rows and all metadata
	// are identical. A versioned locate must detect the byte and stop before
	// evicting or reparsing the valid snapshot.
	auto edit = comment;
	edit[edit.size () / 2] = 'y';
	middle->set_content (encode (edit));
	reject (live, jump);
	assert (live.parse_count () == 1);
	middle->set_content (encode (comment));
	track->set_property ("lead-ms", 10);
	reject (live, jump);
	track->set_property ("lead-ms", 0);
	track->set_property ("pattern", "^Борис$");
	reject (live, jump);
	track->remove_property ("pattern");
	assert (tracks.front ()->set_name ("Борис"));
	reject (live, jump);
	assert (tracks.front ()->set_name ("ЛЕНА"));
	session.config.set_auto_play (true);
	reject (live, jump);
	session.config.set_auto_play (false);
	session.set_deletion_in_progress ();
	reject (live, jump, "Session is closing");
	session.clear_deletion_in_progress ();
	session.maybe_enable_record ();
	assert (session.get_record_enabled ());
	reject (live, jump, "Cannot locate while recording or record-enabled");
	session.disable_record (false, true);
	MCPCues other (session, &ui, running);
	assert (request (other, q).version != page.version);
	reject (other, jump);
	assert (!session.transport_rolling () && session.transport_sample () == 0);
	assert (request (live, jump).target_sample == 240000);
	const auto deadline = std::chrono::steady_clock::now () + 2s;
	while (session.transport_sample () != 240000 && std::chrono::steady_clock::now () < deadline) {
		std::this_thread::sleep_for (2ms);
	}
	auto arrived = request (live, jump);
	assert (arrived.playhead_ms == 5000 && arrived.rows.front ().active);
	assert (live.parse_count () == 1 && live.filter_count () == 1);

	// A page must own its copies after both the Rust result and filter are
	// evicted. A failed parse must not retain a usable old listing.
	middle->set_content (encode (edit));
	auto revised = request (live, q);
	assert (revised.version != page.version && revised.rows.front ().id != jump.cue_id);
	assert (page.rows.front ().text == "Первая" && page.rows.front ().actor == "Лена");
	reject (live, jump);
	middle->set_content (encode (std::string (1, '\0')));
	try {
		request (live, q);
		assert (false);
	} catch (const std::runtime_error&) {
		assert (live.parse_count () == 3);
	}
	middle->set_content (encode (comment));
	assert (request (live, q).version == page.version && live.parse_count () == 4);

	// Stop with the owner callback queued and its dispatch deliberately held.
	auto pending = std::async (std::launch::async, [&] { return live.query (jump); });
	assert (pending.wait_for (20ms) == std::future_status::timeout);
	running.store (false);
	assert (pending.wait_for (500ms) == std::future_status::ready);
	try {
		pending.get ();
		assert (false);
	} catch (const std::runtime_error& e) {
		const std::string reason = e.what ();
		assert (reason == "MCP is stopping" || reason == "Session owner did not respond");
	}
	g_main_context_iteration (nullptr, false);
}
} // namespace

int main (int argc, char** argv)
{
	using namespace ARDOUR;
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "MCP snapshot", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, std::string (argv[1]) + "/Snapshot", "Snapshot", &profile);
			exercise (session, ui);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  MCP versioned locate, exact bytes, ownership, activation, shutdown\n";
}
