/* SPDX-License-Identifier: GPL-3.0-or-later
 * Differential cue probe. Compiled by test_cues_parity.py, never linked into the editor.
 */
#include <algorithm>
#include <chrono>
#include <cmath>
#include <future>
#include <iostream>
#include <map>
#include <tuple>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/automation_control.h"
#include "ardour/playlist.h"
#include "ardour/session.h"
#include "ardour/rc_configuration.h"
#include "lua/luastate.h"
#include "test_ui.h"
#include "libs/surfaces/mcp_http/mcp_cues.h"
#include "libs/ardour/dawlab_lua_cues.h"
#include "dub_cuebook.h"
#include "dub_draft.h"

#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
using namespace ArdourSurface;
using namespace std::chrono_literals;

namespace {
struct AudioTimeAxisView {
	std::shared_ptr<AudioTrack> track;
	auto route () const { return track; }
};

#include "editor.inc"

const std::string ass = "[Events]\nFormat: Start, End, Name, Text\n"
    "Dialogue: 0:00:00.00,0:00:00.10,Ян,A\n"
    "Dialogue: 0:00:00.05,0:00:03.00,Ника,B\n"
    "Dialogue: 0:00:01.00,0:00:02.00,Ян,C\n"
    "Dialogue: 0:00:01.00,0:00:01.50,НИКА,D\n"
    "Dialogue: 0:00:08.00,0:00:09.00,Ника,E\n";
const std::string srt =
    "1\n00:00:01,001 --> 00:00:02,501\nНика: F\n\n"
    "2\n00:00:01,501 --> 00:00:03,001\nЯн: G\n\n"
    "3\n00:00:04,000 --> 00:00:05,000\nH\n";

int gaps = 0;
void gap (const char* description)
{
	++gaps;
	std::cout << "DIFF  " << description << std::endl;
}

template<class Predicate>
void wait_for (const char* what, Predicate done, Session* debug = nullptr)
{
	const auto deadline = std::chrono::steady_clock::now () + 4s;
	while (!done ()) {
		if (std::chrono::steady_clock::now () >= deadline) {
			std::cerr << "Timeout: " << what << std::endl;
			if (debug) {
				std::cerr << "sample=" << debug->transport_sample () << " speed=" << debug->actual_speed ()
				          << " stopped=" << debug->transport_stopped () << " rolling=" << debug->transport_rolling ()
				          << " locating=" << debug->locate_initiated () << " declick=" << debug->declick_in_progress () << std::endl;
			}
			std::abort ();
		}
		g_main_context_iteration (nullptr, false);
		g_usleep (1000);
	}
}

XMLNode* install (Session& s, const std::string& data, int offset, int lead)
{
	auto* xml = new XMLNode ("DAWLabSubtitles");
	xml->set_property ("version", 1);
	xml->set_property ("source", "synthetic");
	xml->set_property ("lead-ms", lead);
	xml->set_property ("offset-ms", offset);
	auto* encoded = g_base64_encode (reinterpret_cast<const guchar*> (data.data ()), data.size ());
	xml->add_child ("Chunk")->add_content (encoded);
	g_free (encoded);
	s.add_extra_xml (*xml);
	return s.extra_xml ("DAWLabSubtitles");
}

struct Probe {
	Session& s;
	std::shared_ptr<AudioTrack> track;
	lua_State* L;
	std::atomic<bool> running {true};
	MCPCues live;

	Probe (Session& session, TestUI& ui, lua_State* state)
	    : s (session), L (state), live (s, &ui, running)
	{
		auto tracks = s.new_audio_track (1, 2, nullptr, 1, "нИкА", PresentationInfo::max_order);
		assert (tracks.size () == 1);
		track = tracks.front ();
		s.set_session_extents (Temporal::timepos_t (0), Temporal::timepos_t (4800000));
		s.config.set_auto_play (false);
		DawlabLua::bind (L);
		DawlabLua::set_session (L, &s);
	}

	~Probe () { DawlabLua::set_session (L, nullptr); }

	CuePage mcp (const CueQuery& q)
	{
		auto job = std::async (std::launch::async, [&] { return live.query (q); });
		wait_for ("owner dispatch", [&] { return job.wait_for (0ms) == std::future_status::ready; });
		return job.get ();
	}

	CuePage lua (const CueQuery& q)
	{
		assert (lua_gettop (L) == 0);
		lua_getglobal (L, "ARDOUR");
		lua_getfield (L, -1, "DAWLab");
		lua_getfield (L, -1, q.cue_id.empty () ? "cues_list" : "cues_locate");
		lua_newtable (L);
		auto put = [&] (const char* key, const std::string& value) {
			if (!value.empty ()) {
				lua_pushstring (L, value.c_str ());
				lua_setfield (L, -2, key);
			}
		};
		put ("track", q.track);
		put ("if_version", q.if_version);
		put ("cue_id", q.cue_id);
		lua_pushboolean (L, q.active_only);
		lua_setfield (L, -2, "active_only");
		if (q.cue_id.empty ()) {
			lua_pushinteger (L, q.limit);
			lua_setfield (L, -2, "limit");
			lua_pushinteger (L, q.offset);
			lua_setfield (L, -2, "offset");
		}
		assert (lua_pcall (L, 1, 3, 0) == 0);
		if (lua_isnil (L, -3)) {
			std::string code = lua_tostring (L, -2);
			lua_settop (L, 0);
			throw std::runtime_error (code);
		}
		lua_pop (L, 2);
		auto string = [&] (const char* key) {
			lua_getfield (L, -1, key);
			assert (lua_type (L, -1) == LUA_TSTRING);
			std::string value = lua_tostring (L, -1);
			lua_pop (L, 1);
			return value;
		};
		auto integer = [&] (const char* key) {
			lua_getfield (L, -1, key);
			assert (lua_isinteger (L, -1));
			int64_t value = lua_tointeger (L, -1);
			lua_pop (L, 1);
			return value;
		};
		auto flag = [&] (const char* key) {
			lua_getfield (L, -1, key);
			assert (lua_isboolean (L, -1));
			bool value = lua_toboolean (L, -1);
			lua_pop (L, 1);
			return value;
		};
		CuePage result;
		result.version = string ("version");
		result.playhead_ms = integer ("playhead_ms");
		result.lead_ms = integer ("lead_ms");
		result.offset_ms = integer ("offset_ms");
		result.auto_play = flag ("auto_play");
		if (q.cue_id.empty ()) {
			result.count = integer ("count");
			assert (integer ("offset") == int64_t (q.offset));
		} else {
			result.target_sample = integer ("target_sample");
		}
		lua_getfield (L, -1, "rows");
		const size_t n = lua_rawlen (L, -1);
		for (size_t i = 1; i <= n; ++i) {
			lua_rawgeti (L, -1, i);
			result.rows.push_back ({string ("id"), string ("actor"), string ("text"),
			                        integer ("start_ms"), integer ("end_ms"), integer ("locate_ms"), flag ("active")});
			lua_pop (L, 1);
		}
		lua_settop (L, 0);
		return result;
	}

	void park (samplepos_t sample)
	{
		if (!s.transport_stopped ()) {
			s.request_stop ();
			wait_for ("stop", [&] { return s.transport_stopped (); });
		}
		s.config.set_auto_play (false);
		s.request_locate (sample, false, MustStop);
		wait_for ("locate", [&] { return s.transport_sample () == sample && !s.locate_pending () && s.transport_stopped (); });
	}

	void compare (bool scoped, std::string expected, int offset, int lead, std::string active)
	{
		Controller c {s, {track}};
		c.load ();
		auto* view = scoped ? c.active () : nullptr;
		auto settings = c.settings (view);
		assert (settings.offset_ms == offset && settings.preroll_ms == lead);
		Dubbing::CueBook book (c.rows);
		book.reset (c.matches (view, settings));
		book.search ("", "");
		std::string ids;
		for (auto i : book.ids ()) ids += c.rows[i].text.back ();
		assert (ids == expected && c.notice.empty ());
		const auto focus = highlight (&s, book, settings);
		assert (active.empty () ? focus == SIZE_MAX : (focus < c.rows.size () && c.rows[focus].text.back () == active.back ()));

		for (bool only : {false, true}) {
			const auto& wanted = only ? active : expected;
			CueQuery q;
			q.track = route_id (view);
			q.active_only = only;
			q.limit = 2;
			std::string mv, lv;
			do {
				q.if_version = mv;
				auto m = mcp (q);
				q.if_version = lv;
				auto l = lua (q);
				assert (m.version != l.version);
				if (!q.offset) {
					mv = m.version;
					lv = l.version;
				}
				for (const auto* p : {&m, &l}) {
					assert (p->count == wanted.size () && p->rows.size () == std::min (q.limit, wanted.size () - q.offset));
					assert (p->version == (p == &m ? mv : lv) && !p->auto_play);
					assert (p->lead_ms == lead && p->offset_ms == offset && p->playhead_ms == s.transport_sample () / 48);
					for (size_t i = 0; i < p->rows.size (); ++i) {
						const auto& row = p->rows[i];
						const char key = wanted[q.offset + i];
						const auto& original = c.rows.at (book.ids ().at (ids.find (key)));
						auto span = Dubbing::span (original, offset, lead);
						assert (row.actor == original.actor && row.text == original.text);
						assert (row.start_ms == span.start && row.end_ms == span.end && row.locate_ms == span.locate);
						assert (row.active == (active.find (key) != std::string::npos));
					}
				}
				q.offset += q.limit;
			} while (q.offset < wanted.size ());
		}
	}

	void lists ()
	{
		auto* xml = install (s, ass, -100, 500);
		park (0);
		compare (false, "BCDE", -100, 500, "B");
		compare (true, "BDE", -100, 500, "B");
		park (900 * 48);
		compare (false, "BCDE", -100, 500, "BCD");
		compare (true, "BDE", -100, 500, "BD");
		park (1400 * 48);
		compare (false, "BCDE", -100, 500, "BC");
		park (1900 * 48);
		compare (false, "BCDE", -100, 500, "B");
		auto* local = xml->add_child ("Track");
		local->set_property ("id", track->id ().to_s ());
		local->set_property ("lead-ms", 50000);
		local->set_property ("offset-ms", 150);
		local->set_property ("pattern", "^Ян$");
		compare (true, "AC", 150, 30000, "C");
		local->set_property ("pattern", "");
		local->set_property ("match", false);
		local->set_property ("lead-ms", -1);
		compare (true, "ABCDE", 150, 0, "BC");
		local->set_property ("match", true);
		assert (track->set_name ("Voice"));
		compare (true, "ABCDE", 150, 0, "BC");
		assert (track->set_name ("нИкА"));
		xml->set_property ("pattern", "(?i)^ника$");
		compare (false, "BDE", -100, 500, "B");
		xml->set_property ("pattern", "[");
		Controller bad {s, {track}};
		bad.load ();
		assert (bad.matches (nullptr, bad.defaults).empty () && !bad.notice.empty ());
		try { mcp ({}); assert (false); } catch (std::runtime_error const& e) { assert (bad.notice == e.what ()); }
		try { lua ({}); assert (false); } catch (std::runtime_error const& e) { assert (std::string (e.what ()) == "filter"); }

		xml = install (s, srt, 99, 700);
		park (1600 * 48);
		compare (false, "FGH", 99, 700, "FG");
		compare (true, "F", 99, 700, "F");
		xml->set_property ("pattern", "^$");
		compare (false, "H", 99, 700, "");
		std::cout << "PASS  ASS/SRT scopes, regex, lead, offset, overlap, active pages" << std::endl;
	}

	void edges ()
	{
		auto* xml = install (s, ass, -100, 500);
		park (900 * 48 - 1);
		Controller c {s, {track}};
		c.load ();
		Dubbing::CueBook book (c.rows);
		book.reset (c.matches (nullptr, c.defaults));
		book.search ("", "");
		CueQuery q;
		q.active_only = true;
		auto m = mcp (q), l = lua (q);
		assert (m.count == l.count && m.playhead_ms == l.playhead_ms);
		for (auto* p : {&m, &l}) {
			std::string ids;
			for (const auto& row : p->rows) ids += row.text;
			assert (ids == (p->count == 3 ? "BCD" : "B"));
		}
		const auto focus = highlight (&s, book, c.defaults);
		assert (c.rows.at (focus).text == "B");
		if (m.count == 3 && m.playhead_ms == 900) {
			gap ("sample 43199: UI B, MCP/Lua BCD (round to 900 ms)");
		} else {
			assert (m.count == 1 && m.playhead_ms == 899);
		}
		xml->set_property ("version", 2);
		Controller unknown {s, {track}};
		unknown.load ();
		assert (unknown.rows.empty () && !unknown.notice.empty ());
		try { lua ({}); assert (false); } catch (std::runtime_error const& e) { assert (std::string (e.what ()) == "document"); }
		try {
			const auto page = mcp ({});
			if (page.count) {
				assert (page.count == 4);
				gap ("XML version 2: UI/Lua reject, MCP returns four rows");
			}
		} catch (std::runtime_error const& e) {
			const std::string what (e.what ());
			assert (what.find ("version") != std::string::npos || what.find ("subtitles") != std::string::npos);
		}
	}

	enum Path { Editor, MCP, Lua };
	static constexpr samplepos_t target = 355200; // (8000 - 100 - 500) * 48

	bool jump (Path path)
	{
		if (path == Editor) {
			Controller c {s, {track}};
			c.load ();
			assert (c.rows.size () == 5 && c.rows.back ().text == "E");
			c.step (0, true, 4);
			return c.cursors.count ("") && c.cursors.at ("").index == 4;
		}
		auto query = [&] (const CueQuery& q) { return path == MCP ? mcp (q) : lua (q); };
		auto page = query ({});
		assert (page.count == 4 && page.rows.back ().text == "E" && page.auto_play == s.config.get_auto_play ());
		CueQuery q;
		q.cue_id = page.rows.back ().id;
		q.if_version = page.version;
		try {
			auto reply = query (q);
			assert (reply.rows.size () == 1 && reply.target_sample == target);
			return true;
		} catch (std::runtime_error const& e) {
			const std::string error (e.what ());
			if (error != "record" && error != "Cannot locate while recording or record-enabled") throw;
			return false;
		}
	}

	void transport ()
	{
		install (s, ass, -100, 500);
		const bool input = s.config.get_auto_input ();
		for (double speed : {0., 1., 0.5, -1.}) {
			for (bool play : {false, true}) {
				double first = 0;
				for (Path path : {Editor, MCP, Lua}) {
					park (720000);
					s.config.set_auto_play (play);
					if (speed != 0) {
						s.request_roll ();
						wait_for ("initial roll", [&] { return s.transport_rolling () && s.transport_sample () > 724096; }, &s);
						s.request_transport_speed (speed);
						wait_for ("initial speed", [&] { return s.actual_speed () == speed && s.transport_rolling (); }, &s);
						// A speed change may involve a direction reversal or a declick.
						// Require progress in that direction before requesting the cue.
						const auto start = s.transport_sample ();
						wait_for ("settled speed", [&] {
							const auto distance = s.transport_sample () - start;
							return s.actual_speed () == speed && s.transport_rolling () &&
							       !s.locate_initiated () && !s.declick_in_progress () &&
							       (speed > 0 ? distance > 4096 : distance < -4096);
						}, &s);
					}
					std::cout << "CHECK  " << (path == Editor ? "UI" : path == MCP ? "MCP" : "Lua")
					          << " before=" << speed << " auto=" << play << std::endl;
					std::atomic<bool> landed {false};
					PBD::ScopedConnection connection;
					s.Located.connect_same_thread (connection, [&] { if (s.transport_sample () == target) landed.store (true); });
					assert (jump (path));
					wait_for ("cue position", [&] { return landed.load () && !s.locate_pending (); });
					if (speed || play) {
						wait_for ("resume", [&] {
							const auto distance = s.transport_sample () - target;
							return s.transport_rolling () && (speed < 0 ? distance < -4096 : distance > 4096);
						}, &s);
					} else {
						assert (s.transport_stopped () && s.transport_sample () == target);
					}
					const auto after = s.actual_speed ();
					if (path == Editor) first = after;
					assert (after == first && s.config.get_auto_input () == input && !s.get_record_enabled ());
					assert (s.config.get_auto_play () == play);
					if (after < 0) {
						// Cross the reverse preroll point in the forward direction before
						// reusing the same target. Otherwise the engine queues a second
						// TransportStateChange at the same sample on the next pass.
						park (target - 9600);
						s.request_roll ();
						wait_for ("forward pass", [&] { return s.transport_sample () > target + 4096; });
					}
				}
				std::cout << "SPEED  before=" << speed << " auto=" << play << " after=" << first << " target=" << target << std::endl;
				assert (first == (speed ? speed : (play ? 1. : 0.)));
			}
		}
	}

	void recording ()
	{
		park (0);
		s.set_all_tracks_record_enabled (true);
		wait_for ("track armed", [&] { return track->rec_enable_control ()->get_value () > 0; });
		g_usleep (200000);
		s.maybe_enable_record ();
		assert (s.get_record_enabled () && !s.actively_recording ());
		assert (!jump (MCP) && !jump (Lua));
		if (jump (Editor)) {
			wait_for ("pending UI position", [&] { return s.transport_sample () == target && !s.locate_pending (); });
			assert (s.transport_stopped () && s.get_record_enabled ());
			gap ("record enabled, Auto Play off: UI moves to 355200, MCP/Lua reject");
			park (0);
		}
		s.config.set_auto_play (true);
		assert (s.get_record_enabled () && !s.actively_recording ());
		assert (!jump (MCP) && !jump (Lua));
		g_usleep (50000);
		assert (s.transport_sample () == 0 && s.transport_stopped ());
		if (jump (Editor)) {
			wait_for ("pending UI recording", [&] { return s.actively_recording () && s.transport_sample () > target + 4096; });
			gap ("record enabled + Auto Play: UI starts a take, MCP/Lua reject");
		} else {
			assert (s.transport_stopped () && s.transport_sample () == 0);
			s.request_roll ();
			wait_for ("manual recording", [&] { return s.actively_recording () && s.transport_sample () > 4096; });
		}
		const auto before = s.transport_sample ();
		assert (!jump (Editor) && !jump (MCP) && !jump (Lua));
		wait_for ("continuous recording", [&] { return s.transport_sample () > before + 4096; });
		assert (s.actively_recording ());
		s.request_stop ();
		wait_for ("retained take", [&] { return s.transport_stopped () && track->playlist ()->n_regions () == 1; });
		s.disable_record (false, true);
		s.set_all_tracks_record_enabled (false);
		wait_for ("disarm", [&] { return track->rec_enable_control ()->get_value () == 0; });
		std::cout << "PASS  active record blocks UI/MCP/Lua, one take retained" << std::endl;
	}
};
} // namespace

int main (int argc, char** argv)
{
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	Config->set_processor_usage (1);
	Config->set_io_thread_count (1);
	Session::set_disable_all_loaded_plugins (true);
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Parity", ""));
		assert (!engine->set_sample_rate (48000) && !engine->set_buffer_size (256) && !engine->start ());
		{
			LuaState lua (true, true);
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, std::string (argv[1]) + "/Cues", "Cues", &profile);
			Probe probe (session, ui, lua.getState ());
			probe.lists ();
			probe.edges ();
			probe.transport ();
			probe.recording ();
			// Stop the Dummy thread while the session's Butler can still
			// collect its cross-thread event pool.
			engine->stop ();
		}
	}
	ARDOUR::cleanup ();
	std::cout << "Known differences: " << gaps << std::endl;
	return gaps ? 2 : 0;
}
