/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <atomic>
#include <iostream>
#include <thread>

#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/automation_control.h"
#include "ardour/luabindings.h"
#include "ardour/playlist.h"
#include "ardour/session.h"
#include "lua/luastate.h"
#include "surfaces/mcp_http/mcp_cues.h"
#include "test_ui.h"

#undef NDEBUG
#include <cassert>

using namespace ARDOUR;

namespace {

void
run (lua_State* L, const char* code)
{
	if (luaL_dostring (L, code)) {
		std::cerr << lua_tostring (L, -1) << '\n' << code << std::endl;
		std::abort ();
	}
	assert (lua_gettop (L) == 0);
}

template <class Predicate>
void
wait_until (const char* description, Predicate reached)
{
	for (int i = 0; i < 1500 && !reached (); ++i) {
		g_main_context_iteration (nullptr, false);
		g_usleep (2000);
	}
	if (!reached ()) {
		std::cerr << "Timeout waiting for " << description << std::endl;
		std::abort ();
	}
}

const std::string ass = "[Events]\nFormat: Start, End, Name, Text\n"
    "Dialogue: 0:00:00.00,0:00:00.10,Лена,До начала\n"
    "Dialogue: 0:00:00.10,0:00:01.00,Лена,Первый\\Nтекст & <Эхо>\n"
    "Dialogue: 0:00:00.10,0:00:00.60,Борис,Второй\n"
    "Dialogue: 0:00:02.30,0:00:05.00,Лена,Третий\n";

XMLNode*
install (Session& s, const std::string& id, const std::string& text)
{
	auto* xml = new XMLNode ("DAWLabSubtitles");
	xml->set_property ("version", 1);
	xml->set_property ("source", "/missing/never-open.ass");
	xml->set_property ("revision", "same");
	xml->set_property ("document-id", "same");
	xml->set_property ("lead-ms", 500);
	xml->set_property ("offset-ms", -100);
	auto* local = xml->add_child ("Track");
	local->set_property ("id", id);
	local->set_property ("lead-ms", 3000);
	local->set_property ("offset-ms", 100);
	const size_t block = text.size () < 1024 ? 12 : 192 * 1024;
	for (size_t i = 0; i < text.size (); i += block) {
		auto* data = g_base64_encode (reinterpret_cast<const guchar*> (text.data () + i), std::min (block, text.size () - i));
		xml->add_child ("Chunk")->add_content (data);
		g_free (data);
	}
	s.add_extra_xml (*xml);
	return s.extra_xml ("DAWLabSubtitles");
}

/* Direct snapshot reference. No MCP service, dispatcher or socket. */
void
compare (lua_State* L, Session& s, const std::string& id)
{
	std::atomic<bool> running {true};
	ArdourSurface::MCPCues reference (s, nullptr, running);
	for (bool track : {false, true}) {
		for (bool active : {false, true}) {
			ArdourSurface::CueQuery q;
			q.track = track ? id : "";
			q.active_only = active;
			auto expected = reference.query (q);
			lua_pushboolean (L, active);
			lua_setglobal (L, "active");
			lua_pushboolean (L, track);
			lua_setglobal (L, "scoped");
			run (L, "actual=assert(list{track=scoped and track or nil, active_only=active})");
			lua_getglobal (L, "actual");
			auto number = [&] (const char* key) {
				lua_getfield (L, -1, key);
				assert (lua_isinteger (L, -1));
				auto value = lua_tointeger (L, -1);
				lua_pop (L, 1);
				return value;
			};
			auto str = [&] (const char* key) {
				lua_getfield (L, -1, key);
				std::string value = lua_tostring (L, -1);
				lua_pop (L, 1);
				return value;
			};
			assert (number ("count") == (lua_Integer) expected.count && number ("lead_ms") == expected.lead_ms);
			assert (number ("playhead_ms") == expected.playhead_ms && number ("offset_ms") == expected.offset_ms);
			assert (str ("version") != expected.version && str ("warning") == expected.warning);
			lua_getfield (L, -1, "rows");
			assert (lua_rawlen (L, -1) == expected.rows.size ());
			int n = 0;
			for (auto const& row : expected.rows) {
				lua_rawgeti (L, -1, ++n);
				assert (str ("text") == row.text && str ("actor") == row.actor && str ("id") != row.id);
				assert (number ("start_ms") == row.start_ms && number ("end_ms") == row.end_ms);
				assert (number ("locate_ms") == row.locate_ms);
				lua_getfield (L, -1, "active");
				assert (lua_isboolean (L, -1) && lua_toboolean (L, -1) == row.active);
				lua_pop (L, 2);
			}
			lua_pop (L, 2);
		}
	}
}

void
action (lua_State* L, std::string path)
{
	if (luaL_dofile (L, path.c_str ())) {
		std::cerr << lua_tostring (L, -1) << std::endl;
		std::abort ();
	}
	run (L, "invoke=load(string.dump(factory,true))(); invoke()");
}

void
exercise (lua_State* L, Session& s, const std::string& scripts)
{
	auto tracks = s.new_audio_track (1, 2, nullptr, 1, "ЛЕНА", PresentationInfo::max_order);
	assert (tracks.size () == 1);
	auto track = tracks.front ();
	auto id = track->id ().to_s ();
	s.set_session_extents (Temporal::timepos_t (0), Temporal::timepos_t (480000));
	s.config.set_auto_play (false);
	LuaBindings::set_session (L, &s);
	run (L, R"(
		assert(list{}.count == 0)
		for t in Session:get_tracks():iter() do track=t:to_stateful():id():to_s() end
		for _,args in ipairs{{offset=-1},{offset=1},{offset=100001},{limit=0},{limit=101},{limit=1.5},
			{limit="1"},{active_only=1},{track=123},{track=""},{role="\255"},{role="a\0b"},
			{role=string.rep("a",4097)},{if_version="bad"},{activeOnly=true},{cue_id="x"},
			setmetatable({}, {__index=function() error("metamethod") end})} do
			fails("invalid_argument",list(args))
		end
		fails("track",list{track="99999999999"})
		fails("invalid_argument",list())
		fails("invalid_argument",locate{cue_id="x"})
	)");
	auto* xml = install (s, id, ass);
	compare (L, s, id);
	run (L, R"(
		a=assert(list{active_only=true,limit=1})
		assert(a.count==2 and #a.rows==1 and a.next_offset==1 and a.rows[1].active)
		assert(a.rows[1].text=="Первый\nтекст & <Эхо>" and a.rows[1].start_ms==0 and a.rows[1].end_ms==900)
		b=assert(list{active_only=true,offset=a.next_offset,if_version=a.version})
		assert(b.count==2 and #b.rows==1 and not b.next_offset and b.rows[1].id~=a.rows[1].id)
		assert(b.rows[1].actor=="Борис" and b.rows[1].end_ms==500)
		t=assert(list{track=track})
		assert(t.count==3 and t.lead_ms==3000 and t.rows[3].start_ms==2400 and t.rows[3].locate_ms==0)
		assert(list{role="  бОрИс "}.count==1 and list{track=track,role="Борис"}.count==0)
		p=assert(list{})
		assert(p.count==3 and p.rows[3].locate_ms==1700 and not p.auto_play and not p.source)
		fails("stale",list{if_version=p.version,track=track})
		fails("stale",list{if_version=p.version,role="Лена"})
		fails("stale",list{if_version=a.version})
		fails("invalid_argument",locate{cue_id=p.rows[1].id.."0",if_version=p.version})
		fails("invalid_argument",locate{cue_id=p.version..":0",if_version=p.version})
		fails("stale",locate{cue_id=t.rows[1].id,if_version=p.version})
		function jump(page,n) return locate{if_version=page.version,cue_id=page.rows[n].id} end
	)");
	assert (track->set_name ("Борис"));
	run (L, "fails('stale',list{track=track,if_version=t.version}); assert(list{track=track}.count==1)");
	assert (track->set_name ("Voice"));
	run (L, "assert(list{track=track}.count==4)");
	xml->child ("Track")->set_property ("pattern", "^Лена$");
	run (L, "assert(list{track=track}.count==3)");
	xml->child ("Track")->set_property ("pattern", "^Борис$");
	run (L, "assert(list{track=track}.count==1)");
	xml->child ("Track")->set_property ("pattern", "^Лена$");
	xml->set_property ("pattern", "[");
	run (L, "fails('filter',list{})");
	xml->set_property ("pattern", "");
	xml->set_property ("lead-ms", 90000);
	run (L, "fails('stale',jump(p,3)); assert(list{}.lead_ms==30000)");
	xml->set_property ("lead-ms", 500);
	xml->set_property ("version", 2);
	run (L, "fails('document',list{})");
	auto replacement = ass;
	replacement.replace (replacement.find ("Третий"), std::string ("Третий").size (), "Другой");
	install (s, id, replacement);
	run (L, "fails('stale',jump(p,3)); assert(list{}.rows[3].text=='Другой')");
	install (s, id, ass + "Dialogue: 0:00:06.00,0:00:07.00,Ян,Другой\n");
	run (L, "fails('stale',jump(p,3)); assert(list{}.count==4)");
	install (s, id, ass);
	std::thread foreign ([&] { run (L, "fails('thread',list{})"); });
	foreign.join ();
	s.set_deletion_in_progress ();
	run (L, "fails('session',list{})");
	s.clear_deletion_in_progress ();
	LuaBindings::set_session (L, nullptr);
	run (L, "fails('session',jump(p,3))");
	LuaBindings::set_session (L, &s);
	run (L, R"(
		fails("stale",jump(p,3))
		fails("stale",list{offset=1,if_version=p.version})
		fails("stale",locate{cue_id=p.rows[3].id,if_version=list{}.version})
		p=assert(list{})
		a=assert(list{active_only=true})
	)");
	assert (s.transport_sample () == 0 && !s.transport_rolling ());
	std::cout << "PASS  Lua/MCP data parity, overlaps, roles, changes, owner and activation" << std::endl;

	run (L, R"(
		function ardour(meta) assert(meta.type=="EditorAction") end
		Editor={get_selection=function() return {tracks={routelist=function() return Session:get_tracks() end}} end}
		LuaDialog={MessageType={Info=1}, ButtonType={Close=2},
			Message=function(_,msg) return {run=function() message=msg end} end,
			Dialog=function(title,opts)
				assert(title:find("Voice") and opts[1].values[opts[1].default])
				return {run=function() if pick then return {cue=pick} end end}
			end}
	)");
	action (L, scripts + "/dawlab_active.lua");
	run (L, "assert(message:find('&amp; &lt;Эхо&gt;') and message:find('Борис')); message=nil");
	action (L, scripts + "/dawlab_locate.lua");
	run (L, "assert(not message); assert(jump(p,3).target_sample==81600)");
	wait_until ("project pre-roll", [&] { return s.transport_sample () == 81600; });
	assert (!s.transport_rolling ());
	run (L, R"(
		assert(list{if_version=p.version}.count==3)
		fails("stale",list{active_only=true,if_version=a.version})
		fails("stale",locate{active_only=true,if_version=a.version,cue_id=a.rows[1].id})
		pick=list{track=track}.rows[3].id
		invoke()
		assert(not message)
	)");
	wait_until ("track pre-roll", [&] { return s.transport_sample () == 0 && !s.transport_locating (); });
	/* End is exclusive. At 500 ms only the longer of two lines remains. */
	s.request_locate (24000);
	wait_until ("end boundary", [&] { return s.transport_sample () == 24000 && !s.transport_locating (); });
	run (L, R"(
		local live=assert(list{active_only=true,role="лена"})
		assert(live.count==1 and live.playhead_ms==500 and list{active_only=true}.count==1)
		assert(locate{active_only=true,role="лена",if_version=live.version,cue_id=live.rows[1].id}.target_sample==0)
	)");
	wait_until ("active locate", [&] { return s.transport_sample () == 0 && !s.transport_locating (); });
	assert (track->set_name ("ЛЕНА"));
	const bool monitor = s.config.get_auto_input ();
	s.config.set_auto_play (true);
	run (L, "fails('stale',jump(p,3)); p=list{}; assert(p.auto_play)");
	s.set_all_tracks_record_enabled (true);
	wait_until ("arm", [&] { return track->rec_enable_control ()->get_value () > 0; });
	g_usleep (200000);
	s.maybe_enable_record ();
	assert (s.get_record_enabled ());
	run (L, "fails('record',jump(p,3)); assert(list{}.count==3)");
	g_usleep (30000);
	assert (!s.transport_rolling () && s.transport_sample () == 0);
	s.request_roll ();
	wait_until ("record", [&] { return s.actively_recording () && s.transport_sample () > 4096; });
	run (L, "fails('record',jump(p,3))");
	assert (s.actively_recording ());
	s.request_stop ();
	wait_until ("one recorded take", [&] { return s.transport_stopped () && track->playlist ()->n_regions () == 1; });
	s.disable_record (false, true);
	s.set_all_tracks_record_enabled (false);
	wait_until ("disarm", [&] { return track->rec_enable_control ()->get_value () == 0; });
	run (L, "assert(jump(p,3).auto_play)");
	wait_until ("Auto Play", [&] { return s.transport_rolling () && s.transport_sample () >= 90000; });
	assert (!s.get_record_enabled () && s.config.get_auto_input () == monitor);
	s.request_stop ();
	wait_until ("stop", [&] { return s.transport_stopped (); });
	s.config.set_auto_play (false);
	std::cout << "PASS  actions, pre-roll, Auto Play, pending and active record, retained take" << std::endl;

	install (s, id, "1\n00:00:10,000 --> 00:00:11,000\n" + std::string (66000, 'x') +
	               "\n\n2\n00:00:12,000 --> 00:00:13,000\nКонец\n");
	run (L, R"(
		fails("stale",jump(p,3))
		local first=assert(list{})
		assert(first.count==2 and #first.rows==1 and first.next_offset==1 and #first.rows[1].text==66000)
		local last=assert(list{offset=first.next_offset,if_version=first.version})
		assert(#last.rows==1 and not last.next_offset and last.rows[1].text=="Конец")
	)");
	xml = install (s, id, ass);
	xml->add_child ("Chunk")->add_content ("!!!=");
	run (L, "fails('document',list{})");
	std::string many = "[Events]\nFormat: Start, End, Name, Text\nDialogue: bad\n";
	for (int i = 1; i <= 33; ++i) {
		many += "Dialogue: 0:00:02.30,0:00:05.00,Лена," + std::to_string (i) + "\n";
	}
	xml = install (s, id, many);
	xml->remove_nodes_and_delete ("Track");
	/* Inherited project timing, all starts tied, one skipped line. Use the
	 * real dropdown values for next/previous, then cancel on page one. */
	run (L, R"(
		local first=assert(list{track=track})
		assert(first.count==33 and first.warning~="" and first.lead_ms==500 and first.offset_ms==-100)
		local starts={1,17,33,17,1}
		local steps={"next","next","prev","prev"}
		local dialogs=0
		LuaDialog.Dialog=function(_,opts)
			dialogs=dialogs+1
			local option=opts[1]
			assert(tonumber(option.default:match("^%d+"))==starts[dialogs])
			local item=steps[dialogs]
			if item then
				local found=false
				for _,v in pairs(option.values) do if v==item then found=true end end
				assert(found)
			end
			return {run=function() if item then return {cue=item} end end}
		end
		invoke()
		assert(dialogs==5 and not message)
	)");
	install (s, id, "???");
	run (L, "fails('document',list{})");
	install (s, id, ass);
	run (L, "saved=assert(list{})");
	assert (!s.save_state (""));
}

} // namespace

int
main (int argc, char** argv)
{
	assert (argc == 3 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Lua cues", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		LuaState lua (true, true);
		auto* L = lua.getState ();
		LuaBindings::stddef (L);
		LuaBindings::common (L);
		run (L, "assert(ARDOUR.DAWLab==nil)");
		LuaBindings::non_rt (L);
		run (L, R"(
			list,locate=ARDOUR.DAWLab.cues_list,ARDOUR.DAWLab.cues_locate
			function fails(expected,value,code,detail)
				assert(not value and expected==code and #detail>0, tostring(code).." expected "..expected)
			end
			fails("session",list{})
		)");
		std::string dir = std::string (argv[1]) + "/Cues";
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session s (*engine, dir, "Cues", &profile);
			exercise (L, s, argv[2]);
		}
		/* Even a host that missed set_session(nullptr) cannot retain a
		 * usable handle beyond the Session's DropReferences. */
		run (L, "fails('session',list{})");
		{
			Session s (*engine, dir, "Cues");
			auto track = std::dynamic_pointer_cast<AudioTrack> (s.route_by_name ("ЛЕНА"));
			assert (track && track->playlist ()->n_regions () == 1);
			LuaBindings::set_session (L, &s);
			run (L, R"(
				fails("stale",jump(saved,3))
				fails("stale",list{if_version=saved.version,offset=1})
				local current=assert(list{})
				assert(current.count==3 and current.rows[3].text=="Третий")
				fails("stale",locate{if_version=current.version,cue_id=saved.rows[3].id})
			)");
			run (L, "t=assert(list{track=track})");
			s.remove_route (track);
			run (L, "fails('stale',list{track=track,if_version=t.version}); fails('track',list{track=track})");
			LuaBindings::set_session (L, nullptr);
		}
		engine->stop ();
	}

	ARDOUR::cleanup ();
	std::cout << "PASS  SRT page budget, invalid document, close and reopen without source" << std::endl;
}
