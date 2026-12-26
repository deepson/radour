/* SPDX-License-Identifier: GPL-3.0-or-later
 * python3 tools/lab/test_subtitle_history.py after building libardour and Dummy.
 */
#include <algorithm>
#include <chrono>
#include <fstream>
#include <future>
#include <iostream>
#include <memory>
#include <string>

#include "pbd/xml++.h"
#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/rc_configuration.h"
#include "ardour/session.h"
#include "ardour/session_event.h"
#include "ardour/subtitle_command.h"
#include "test_ui.h"

/* Assert in this test, keeping release ABI for all Ardour headers. */
#undef NDEBUG
#include <cassert>

using namespace ARDOUR;

namespace {

constexpr char root[] = "DAWLabSubtitles";
constexpr char label[] = "Параметры реплик";
constexpr int edits = 8;
constexpr char replacement[] =
    "[Events]\nFormat: Start, End, Name, Text\nDialogue: 0:00:02.30,0:00:05.00,Борис,Новая версия\n";

/* Deliberately never create the original ASS. A same-path reload can change
 * the embedded bytes independently of all project and track settings. */
std::unique_ptr<XMLNode>
document (const std::string& track = {}, int lead = 0, const std::string& bytes = {})
{
	auto xml = std::make_unique<XMLNode> (root);
	xml->set_property ("version", 1);
	if (track.empty ()) {
		return xml; // clear
	}
	xml->set_property ("source", "absent.ass");
	xml->set_property ("lead-ms", lead);
	xml->set_property ("offset-ms", -lead);
	constexpr size_t block = 192 * 1024;
	for (size_t i = 0; i < bytes.size (); i += block) {
		auto* data = g_base64_encode (reinterpret_cast<const guchar*> (bytes.data () + i), std::min (block, bytes.size () - i));
		xml->add_child ("Chunk")->add_content (data);
		g_free (data);
	}
	if (lead) {
		auto* role = xml->add_child ("Track");
		role->set_property ("id", track);
		role->set_property ("pattern", lead % 2 ? "^Лена$" : "^Борис$");
		role->set_property ("lead-ms", 1000 + lead);
	}
	return xml;
}

void
check (Session& session, const std::string& track = {}, int lead = 0, const std::string& expected = {}, bool track_exists = true)
{
	auto const* xml = session.extra_xml (root);
	if (track.empty ()) {
		assert (!xml || (!xml->property ("source") && !xml->child ("Chunk") && !xml->child ("Track")));
		return;
	}
	assert (xml && xml->has_property_with_value ("source", "absent.ass"));
	assert (xml->has_property_with_value ("lead-ms", std::to_string (lead)));
	assert (xml->has_property_with_value ("offset-ms", std::to_string (-lead)));
	auto* role = xml->child ("Track");
	if (lead && track_exists) {
		assert (role && role->has_property_with_value ("id", track));
		assert (role->has_property_with_value ("pattern", lead % 2 ? "^Лена$" : "^Борис$"));
		assert (role->has_property_with_value ("lead-ms", std::to_string (1000 + lead)));
	} else {
		assert (!role);
	}
	std::string decoded;
	for (auto const* chunk : xml->children ("Chunk")) {
		gsize size = 0;
		auto* bytes = g_base64_decode (chunk->child_content ().c_str (), &size);
		assert (size && bytes);
		decoded.append (reinterpret_cast<char*> (bytes), size);
		g_free (bytes);
	}
	assert (decoded == expected);
}

size_t
count_nodes (const XMLNode& node, const std::string& name)
{
	size_t result = node.name () == name;
	for (auto const* child : node.children ()) {
		result += count_nodes (*child, name);
	}
	return result;
}

void
check_template (Session& session, const std::string& path)
{
	assert (g_path_is_absolute (path.c_str ()) && !g_file_test (path.c_str (), G_FILE_TEST_EXISTS));
	const XMLNode original (*session.extra_xml (root));
	assert (original.child ("Chunk") && original.child ("Track") && !session.dirty ());
	assert (!session.save_template (path));
	XMLTree tree;
	assert (tree.read (path + "/Clean.template") && tree.root ()->child ("Routes"));
	assert (!count_nodes (*tree.root (), root));
	assert (session.extra_xml (root) && *session.extra_xml (root) == original && !session.dirty ());
}

void
check_concurrent_save (Session& session, const std::string& track, const std::string& original, const std::string& file)
{
	using namespace std::chrono_literals;
	/* Make both undo and redo actionable. Check after each attempt so two
	 * incorrectly accepted operations cannot cancel one another out. */
	session.undo (1);
	check (session, track, edits - 1, original);
	const XMLNode before (*session.extra_xml (root));
	auto unchanged = [&] {
		assert (session.undo_depth () == edits && session.redo_depth () == 1);
		assert (session.extra_xml (root) && *session.extra_xml (root) == before);
	};
	unchanged ();

	/* Model an OSC save after the suspend check but before copying Extra.
	 * A bounded wait also catches blocking on the save lock from the UI. */
	std::promise<void> entered, resume;
	auto ready = entered.get_future ();
	auto release = resume.get_future ();
	auto worker = std::async (std::launch::async, [&] {
		SessionEvent::create_per_thread_pool ("subtitle save", 512);
		PBD::ScopedConnection gate;
		session.SessionSaveUnderway.connect_same_thread (gate, [&] {
			entered.set_value ();
			assert (release.wait_for (5s) == std::future_status::ready);
		});
		return session.save_state ("");
	});
	assert (ready.wait_for (5s) == std::future_status::ready);
	assert (!SubtitleCommand::commit (session, document (track, edits + 1), true, label));
	unchanged ();
	session.undo (1);
	unchanged ();
	session.redo (1);
	unchanged ();
	resume.set_value ();
	assert (worker.wait_for (10s) == std::future_status::ready && !worker.get ());
	unchanged ();
	XMLTree saved;
	assert (saved.read (file));
	const auto* extra = saved.root ()->child ("Extra");
	assert (extra && extra->child (root) && *extra->child (root) == before);

	session.undo (1);
	check (session, track, edits - 2, original);
	session.redo (2);
	check (session, track, edits, original);
	assert (!session.redo_depth () && !session.save_state ("") && !session.dirty ());
}

void
check_foreign_settings (Session& session)
{
	const XMLNode original (*session.extra_xml (root));
	assert (original.property ("revision") && original.property ("document-id"));
	/* Mutate an otherwise restorable command in a separate snapshot. The
	 * rejected command must not leave an empty step on the undo stack. */
	XMLTree tree;
	assert (tree.read (session.path () + "/Voice.history"));
	const auto& transactions = tree.root ()->children ("UndoTransaction");
	assert (transactions.size () == edits);
	auto* command = transactions.back ()->child ("DAWLabSubtitleCommand");
	assert (command && command->child (root));
	std::unique_ptr<SubtitleCommand> valid (SubtitleCommand::restore (session, *command));
	assert (valid);
	std::string expected;
	assert (command->get_property ("expected", expected) && !expected.empty ());
	command->child (root)->set_property ("revision", expected);
	assert (!SubtitleCommand::restore (session, *command));
	assert (tree.write (session.path () + "/Corrupt.history"));
	assert (!session.restore_history ("Corrupt") && session.undo_depth () == edits - 1);
	assert (*session.extra_xml (root) == original);

	/* Preserve the revision to isolate each additional guard. Reload the
	 * same saved settings command for each case without saving the mutation. */
	for (int flags = 1; flags <= 3; ++flags) {
		assert (!session.restore_history ("") && session.undo_depth () == edits && session.next_undo () == label);
		auto* current = session.extra_xml (root);
		if (flags & 1) {
			current->set_property ("version", 2);
		}
		if (flags & 2) {
			current->set_property ("document-id", PBD::UUID ().to_s ());
		}
		const XMLNode foreign (*current);
		session.undo (1);
		assert (session.extra_xml (root) && *session.extra_xml (root) == foreign);
		session.add_extra_xml (*new XMLNode (original));
	}
}

void
create (Session& session, const std::string& track, const std::string& original, const std::string& history)
{
	session.history ().clear ();
	assert (!SubtitleCommand::commit (session, document (track, 1), true, label));
	assert (!session.undo_depth ());
	assert (SubtitleCommand::commit (session, document (track, 0, original), false, "Импорт ASS"));
	assert (session.undo_depth () == 1);

	/* Normal and recovery saves requested inside a protected edit must
	 * both see the final state, and only after the outer edit returns. */
	const auto pending_path = session.path () + "/Voice.pending";
	{
		Session::StateProtector outer (&session);
		{
			Session::StateProtector inner (&session);
			assert (session.save_state ("") == 1);
			assert (session.save_state ("", true) == 1);
		}
		assert (session.dirty () && !std::ifstream (pending_path));
	}
	XMLTree pending;
	assert (!session.dirty () && pending.read (pending_path));
	const auto* extra = pending.root ()->child ("Extra");
	assert (extra && extra->child (root) && *extra->child (root) == *session.extra_xml (root));

	auto corrupt = document (track, 0, replacement);
	corrupt->child ("Chunk")->children ().front ()->set_content ("x=xx");
	assert (!SubtitleCommand::commit (session, std::move (corrupt), false, "Битый импорт"));
	assert (session.undo_depth () == 1 && !session.dirty ());
	session.undo (1);
	check (session);
	session.redo (1);
	check (session, track, 0, original);

	session.begin_reversible_command ("Unrelated edit");
	auto* previous = session.current_reversible_command ();
	assert (previous && !SubtitleCommand::commit (session, document (track, 1), true, label));
	assert (session.current_reversible_command () == previous && !session.collected_undo_commands ());
	session.abort_reversible_command ();
	check (session, track, 0, original);
	assert (session.undo_depth () == 1);

	auto* const first_chunk = session.extra_xml (root)->child ("Chunk");
	assert (first_chunk);
	for (int lead = 1; lead <= edits; ++lead) {
		assert (SubtitleCommand::commit (session, document (track, lead), true, label));
		assert (session.extra_xml (root)->child ("Chunk") == first_chunk);
	}
	check (session, track, edits, original);
	assert (session.undo_depth () == edits + 1 && session.next_undo () == label);
	/* Drop the original import from the *saved* history so every remaining
	 * transaction is metadata only. The session itself still has the ASS. */
	Config->set_saved_history_depth (edits);
	assert (session.save_state ("") == 0 && !session.dirty ());
	assert (SubtitleCommand::commit (session, document (track, edits), true, label));
	assert (SubtitleCommand::commit (session, document (track, edits, original), false, "Повторный импорт"));
	assert (session.undo_depth () == edits + 1 && !session.dirty ());
	XMLTree tree;
	assert (tree.read (history));
	assert (count_nodes (*tree.root (), "DAWLabSubtitleCommand") == edits);
	assert (count_nodes (*tree.root (), "Chunk") == 0);
	std::ifstream in (history, std::ios::binary | std::ios::ate);
	assert (in && in.tellg () > 0 && in.tellg () < 128 * 1024);
	std::cout << "ASS " << original.size () << " bytes, " << edits << " settings edits saved in " << in.tellg () << " bytes\n";
}

void
replace_and_clear (Session& session, const std::string& track, const std::string& original)
{
	assert (!session.restore_history ("") && session.undo_depth () == edits);
	check (session, track, edits, original);
	session.undo (edits);
	check (session, track, 0, original);
	assert (session.dirty () && session.redo_depth () == edits);
	session.redo (edits);
	check (session, track, edits, original);
	assert (SubtitleCommand::commit (session, document (track, edits, replacement), false, "Обновить ASS"));
	assert (SubtitleCommand::commit (session, document (), false, "Убрать ASS"));
	check (session);
	session.undo (2);
	check (session, track, edits, original);
	session.redo (2);
	check (session);
	Config->set_saved_history_depth (32);
	assert (!session.save_state (""));
}

void
restore_cleared (Session& session, const std::string& track, const std::string& original)
{
	assert (!session.restore_history ("") && session.undo_depth () == edits + 2);
	check (session);
	session.undo (1);
	check (session, track, edits, replacement);
	session.undo (1);
	check (session, track, edits, original);
	session.undo (edits);
	check (session, track, 0, original);
	session.redo (edits + 2);
	check (session);

	session.undo (1);
	assert (SubtitleCommand::commit (session, document (track, 1), true, label));
	assert (!session.redo_depth ());
	check (session, track, 1, replacement);
	/* Removing a track must not invalidate project edits or revive the
	 * removed override when crossing either kind of command. */
	PBD::ID const id (track);
	assert (session.route_by_id (id));
	session.remove_route (session.route_by_id (id));
	assert (!session.route_by_id (id));
	session.undo (1);
	check (session, track, edits, replacement, false);
	session.undo (1);
	check (session, track, edits, original, false);
	session.redo (2);
	check (session, track, 1, replacement, false);
	assert (!session.route_by_id (id));
	/* A different import outside the command's chain must not inherit stale
	 * settings merely because it has the same source filename. */
	auto foreign = document (track, 1, original);
	foreign->remove_nodes_and_delete ("Track");
	session.add_extra_xml (*foreign.release ());
	session.undo (1);
	check (session, track, 1, original, false);
}

} // namespace

int main (int argc, char** argv)
{
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Subtitle history", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		Config->set_save_history (true);
		Config->set_history_depth (32);
		std::string const dir = std::string (argv[1]) + "/Voice";
		std::string track;
		std::string original = "[Script Info]\n";
		while (original.size () < 2 * 1024 * 1024) {
			original += ";" + std::string (1024, 'x') + "\n";
		}
		original += "[Events]\nFormat: Start, End, Name, Text\nDialogue: 0:00:00.50,0:00:02.50,Лена,Первая версия\n";
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, dir, "Voice", &profile);
			auto tracks = session.new_audio_track (1, 2, nullptr, 1, "Лена", PresentationInfo::max_order);
			assert (tracks.size () == 1);
			track = tracks.front ()->id ().to_s ();
			create (session, track, original, dir + "/Voice.history");
			check_template (session, std::string (argv[1]) + "/Clean");
			check_concurrent_save (session, track, original, dir + "/Voice.ardour");
			check_foreign_settings (session);
		}
		{
			Session session (*engine, dir, "Voice");
			assert (session.route_by_id (PBD::ID (track)));
			replace_and_clear (session, track, original);
		}
		{
			Session session (*engine, dir, "Voice");
			restore_cleared (session, track, original);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  clean template, concurrent save, foreign versions and document IDs, corrupt history\n";
	std::cout << "PASS  subtitle settings, ASS import, replacement, clear, twice reopened history, removed track, stale snapshot\n";
}
