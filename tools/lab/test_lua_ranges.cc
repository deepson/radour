/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <iostream>
#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/luabindings.h"
#include "ardour/playlist.h"
#include "ardour/session.h"
#include "lua/luastate.h"
#include "test_ui.h"

#undef NDEBUG
#include <cassert>
using namespace ARDOUR;

namespace {

void
run (lua_State* L, const char* text)
{
	if (luaL_dostring (L, text)) {
		std::cerr << lua_tostring (L, -1) << '\n' << text << std::endl;
		std::abort ();
	}
}

void
install (Session& s, std::string id, unsigned count = 0)
{
	std::string doc = "[Events]\nFormat: Start, End, Name, Text\n";
	if (count) {
		for (unsigned i = 0; i < count; ++i) {
			doc += "Dialogue: 0:00:01.00,0:00:02.00,Лена," + std::to_string (i) + "\n";
		}
	} else {
		doc += "Dialogue: 0:00:01.00,0:00:02.00,Лена,Раз\\N& <два>\n"
		       "Dialogue: 0:00:01.00,0:00:02.00,Лена,Раз\\N& <два>\n"
		       "Dialogue: 0:00:01.00,0:00:02.00,Ян,Другой\n"
		       "Dialogue: 0:00:03.00,0:00:04.00,Лена,Конец\n";
	}
	auto* xml = new XMLNode ("DAWLabSubtitles");
	xml->set_property ("version", 1);
	xml->set_property ("source", "/missing/never-open.ass");
	auto* tr = xml->add_child ("Track");
	tr->set_property ("id", id);
	tr->set_property ("offset-ms", 100);
	tr->set_property ("lead-ms", 2000);
	auto* data = g_base64_encode (reinterpret_cast<const guchar*> (doc.data ()), doc.size ());
	xml->add_child ("Chunk")->add_content (data);
	g_free (data);
	s.add_extra_xml (*xml);
}

void
exercise (lua_State* L, Session& s)
{
	auto track = s.new_audio_track (1, 2, nullptr, 1, "ЛЕНА", PresentationInfo::max_order).front ();
	auto id = track->id ().to_s ();
	auto* other = s.locations ()->add_range (Temporal::timepos_t (48000), Temporal::timepos_t (96000));
	other->set_name ("Чужой диапазон");
	other->lock ();
	s.locations ()->add (new Location (s, Temporal::timepos_t (0), Temporal::timepos_t (0), "Маркер", Location::IsMark));
	auto initial = s.locations ()->list ().size ();
	auto history = s.undo_depth ();
	auto check = [&] (size_t added) {
		assert (s.locations ()->list ().size () == initial + added);
		assert (!s.transport_rolling () && s.transport_sample () == 0 && !track->playlist ()->n_regions ());
		assert (s.undo_depth () == history);
	};
	install (s, id);
	LuaBindings::set_session (L, &s);
	/* Negative control. A bare add_range has no native Undo command,
	 * even inside a HistoryOwner transaction. Remove only this fixture. */
	run (L, R"(
		Session:begin_reversible_command("range control")
		local locs=Session:locations()
		control=locs:add_range(Temporal.timepos_t(10),Temporal.timepos_t(1000))
		Session:commit_reversible_command(nil)
	)");
	check (1);
	run (L, "Session:locations():remove(control); control=nil");
	check (0);
	run (L, R"(
		invoke=load(string.dump(factory,true))()
		mode,shift,role,yes="track","0","",false
		function attempt(expected)
			reply,preview=nil,nil
			invoke()
			if expected then assert(reply and reply:find(expected,1,true),reply or expected)
			else assert(not reply,reply) end
		end
		attempt()
		assert(preview:find("Создать диапазонов — 2") and preview:find("&amp; &lt;два&gt;"))
	)");
	check (0);
	run (L, R"(
		yes=true
		for _,bad in ipairs({"1.5","", "NaN","86400001","-9223372036854775808"}) do
			shift=bad
			attempt("Введите целое")
		end
		shift="86400000"
		attempt("Суммарный")
		shift="-1101"
		attempt("за границы")
		shift="0"
		during=function() Session:cfg():set_auto_play(not Session:cfg():get_auto_play()) end
		attempt("изменился")
	)");
	check (0);
	s.maybe_enable_record ();
	assert (s.get_record_enabled ());
	run (L, "attempt('готовности')");
	s.disable_record (false, true);
	run (L, "during=function() Session:maybe_enable_record(false) end; attempt('готовности')");
	assert (s.get_record_enabled ());
	s.disable_record (false, true);
	check (0);
	run (L, "shift='+25'; attempt(); attempt('уже существуют')");
	check (2);
	bool exact = false;
	for (auto* l : s.locations ()->list ()) {
		if (l->name () == "Реплика · Лена — Раз & <два>") {
			exact = true;
			assert (l->start_sample () == 54000 && l->end_sample () == 102000);
		}
	}
	assert (exact);
	run (L, "mode='undo'; yes=false; attempt(); yes=true");
	check (2);
	run (L, "attempt()");
	check (0);
	assert (other->locked () && other->name () == "Чужой диапазон");
	std::cout << "PASS  preview, offset, stale list, record guards, repeated apply and script Undo\n";

	install (s, id, 201);
	run (L, "mode='project'; shift='0'; attempt('Предел')");
	check (0);
	install (s, id, 101);
	run (L, "attempt(); attempt('уже существуют')");
	check (101);
	run (L, "mode='undo'; attempt()");
	check (0);
	install (s, id);
	s.config.set_default_time_domain (Temporal::AudioTime);
	run (L, "mode='project'; role='ян'; attempt()");
	check (1);
	run (L, "role=''; attempt(); attempt('уже существуют')");
	check (3);
	run (L, R"(
		mode="undo"
		during=function()
			for l in Session:locations():list():iter() do
				if l:name():find("Конец") then l:lock() end
			end
		end
		attempt("заблокированы")
	)");
	check (3);
	assert (!s.have_last_capture_sources ());
	assert (s.save_state ("") == 0);
	LuaBindings::set_session (L, nullptr);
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
		assert (engine && engine->set_backend ("None (Dummy)", "Lua ranges", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		LuaState lua (true, true);
		auto* L = lua.getState ();
		LuaBindings::stddef (L);
		LuaBindings::common (L);
		LuaBindings::non_rt (L);
		/* Only the GTK dialogs and track selection are replaced. */
		run (L, R"(
			assert(ARDOUR.DAWLab and ARDOUR.DAWLab.cues_list)
			function ardour(meta) assert(meta.type=="EditorAction") end
			Editor={get_selection=function() return {tracks={routelist=function() return Session:get_tracks() end}} end}
			LuaDialog={MessageType={Info=1,Question=2},ButtonType={Close=1,Yes_No=2},
				Dialog=function(_,fields)
					local found=false
					for _,v in pairs(fields[1].values) do if v==mode then found=true end end
					assert(found)
					return {run=function() return {scope=mode,shift=shift,role=role} end}
				end,
				Message=function(_,msg,kind)
					return {run=function()
						if kind==1 then reply=msg return 2 end
						preview=msg
						if during then local cb=during; during=nil; cb() end
						return yes and 3 or 4
					end}
				end}
		)");
		assert (!luaL_dofile (L, (std::string (argv[2]) + "/dawlab_ranges.lua").c_str ()));
		std::string dir = std::string (argv[1]) + "/Cues";
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session s (*engine, dir, "Cues", &profile);
			exercise (L, s);
		}
		{
			Session s (*engine, dir, "Cues");
			LuaBindings::set_session (L, &s);
			run (L, R"(
				mode='project'
				attempt('уже существуют')
				assert(not preview)
			)");
			int found = 0;
			for (auto* l : s.locations ()->list ()) {
				if (l->is_range_marker () && l->name ().find ("Реплика · ") == 0) ++found;
				if (l->name () == "Чужой диапазон" && l->locked ()) ++found;
				if (l->name () == "Маркер" && l->is_mark ()) ++found;
			}
			assert (found == 5 && !s.transport_rolling ());
			LuaBindings::set_session (L, nullptr);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  pages, limit, project, role, locked batch, save and reopen\n";
}
