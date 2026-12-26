// SPDX-License-Identifier: GPL-3.0-or-later
#include <iostream>
#include "ardour/ardour.h"
#include "ardour/audioengine.h"
#include "ardour/audio_track.h"
#include "ardour/plugin_manager.h"
#include "insert_labels.h"
#include "test_ui.h"

#undef NDEBUG
#include <cassert>

using namespace ARDOUR;
sigc::signal<void, PluginInsert const*> Inserts::changed;

static std::shared_ptr<PluginInsert>
compressor (Route& route)
{
	auto plugin = find_plugin (route.session (), "urn:ardour:a-comp", LV2);
	assert (plugin);
	return std::make_shared<PluginInsert> (route.session (), route, plugin);
}

static std::string
exercise (Route& route)
{
	using namespace Inserts;
	auto a = compressor (route);
	auto b = compressor (route);
	assert (!route.add_processor (a, PreFader));
	assert (!route.add_processor (b, PostFader));
	assert (number (route, *a) == 1 && number (route, *b) == 2);
	auto const original_name = a->name ();
	auto const param = Evoral::Parameter (PluginAutomation, 0, 4);
	auto threshold = b->automation_control (param);
	assert (threshold && threshold != a->automation_control (param));
	assert (owns_control (route, *b, threshold) && !owns_control (route, *a, threshold));
	auto other = a->automation_control (param);
	WeakAutomationControlList temporary {other, threshold, std::weak_ptr<AutomationControl> ()};
	assert (forget_temporary (temporary, threshold));
	assert (temporary.size () == 1 && temporary.front ().lock () == other);
	assert (!forget_temporary (temporary, threshold));
	assert (forget_temporary (temporary, other) && temporary.empty ());
	auto const value = threshold->get_value ();
	auto const id = threshold->id ();
	// Legacy text-only XML. Preserve unknown extensions when updating a label.
	auto node = a->extra_xml ("MixerLabel", true);
	node->set_property ("text", "Dess");
	node->set_property ("future", 7);
	assert (read (*a).text == "Dess" && read (*a).purpose.empty ());
	Label first {clean ("  Речь\t  <&>_1 \001"), "Пики"};
	Label second {first.text, "Дыхание"};
	assert (short_text ("Ника Иванова", 4) == "Ника…");
	assert (first.text == "Речь <&>_1" && clean (" \t\n ").empty ());
	auto batch = [&route] (std::initializer_list<Edit> edits) {
		std::vector<Edit> const changes (edits);
		return Inserts::apply (route, changes);
	};
	int updates = 0;
	sigc::connection observer = changed.connect ([&] (PluginInsert const*) { ++updates; });
	assert (batch ({{a, read (*a), first}, {b, {}, second}}) == Applied);
	assert (updates == 2 && route.session ().dirty ());
	assert (batch ({{a, first, first}}) == Unchanged && updates == 2);
	assert (batch ({{a, first, {}}, {b, {}, first}}) == Stale && read (*a) == first);
	assert (title (*a, 1) != title (*b, 2) && title (*b, 2).find (original_name) != std::string::npos);
	assert (a->name () == original_name && threshold->get_value () == value);
	assert (node->property ("future"));
	std::unique_ptr<XMLNode> state (&a->get_state ());
	auto copy = std::make_shared<PluginInsert> (route.session (), route);
	{
		auto copy_id = copy->id ();
		PBD::Stateful::ForceIDRegeneration force;
		assert (!copy->set_state (*state, PBD::Stateful::current_state_version));
		copy->update_id (copy_id);
	}
	assert (copy->id () != a->id () && copy->automation_control (param)->id () != a->automation_control (param)->id ());
	assert (read (*copy) == first);
	assert (!route.add_processor (copy, a));
	assert (number (route, *copy) == 1 && number (route, *a) == 2 && number (route, *b) == 3);
	assert (title (*copy, 1) != title (*a, 2));
	assert (owns_control (route, *b, threshold));
	assert (batch ({{copy, first, {}}}) == Applied && read (*a) == first);
	assert (read (*copy) == Label ());
	b->set_name ("Final");
	preserve_destination (*state, *b);
	{
		auto before = b->id ();
		PBD::Stateful::ForceIDRegeneration force;
		assert (!b->set_state (*state, PBD::Stateful::current_state_version));
		b->update_id (before);
	}
	assert (read (*b) == second && b->name () == "Final");
	assert (b->automation_control (param) == threshold && threshold->id () == id);
	auto old_control = copy->automation_control (param);
	assert (owns_control (route, *copy, old_control));
	auto replacement = compressor (route);
	assert (!route.replace_processor (copy, replacement));
	assert (!owns_control (route, *copy, old_control) && !owns_control (route, *replacement, old_control));
	assert (number (route, *copy) == 0 && read (*replacement) == Label ());
	assert (batch ({{a, first, {}}, {copy, {}, first}}) == Stale && read (*a) == first);
	assert (!route.remove_processor (replacement));
	assert (batch ({{replacement, {}, second}}) == Stale);
	assert (number (route, *a) == 1 && number (route, *b) == 2);
	observer.disconnect ();
	PBD::ScopedConnection gate;
	bool checked = false;
	route.session ().SessionSaveUnderway.connect_same_thread (gate, [&] {
		assert (batch ({{a, first, {}}, {b, second, {}}}) == Saving);
		checked = true;
	});
	assert (!route.session ().save_state ("") && checked);
	assert (read (*a) == first && read (*b) == second);
	assert (batch ({{a, first, first}}) == Unchanged && !route.session ().dirty ());
	return id.to_s ();
}

int main (int argc, char** argv)
{
	assert (argc == 2 && ARDOUR::init (true, ""));
	Temporal::reset ();
	{
		TestUI ui;
		auto* engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Inserts", ""));
		assert (!engine->set_sample_rate (48000) && !engine->start ());
		PluginManager::instance ().refresh (true);
		std::string const path = std::string (argv[1]) + "/Voice";
		std::string track, pinned;
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, path, "Voice", &profile);
			auto tracks = session.new_audio_track (1, 1, nullptr, 2, "Лена", PresentationInfo::max_order);
			assert (tracks.size () == 2);
			track = tracks.front ()->id ().to_s ();
			pinned = exercise (*tracks.front ());
			auto a = std::dynamic_pointer_cast<PluginInsert> (tracks.front ()->nth_plugin (0));
			auto other = compressor (*tracks.back ());
			assert (!tracks.back ()->add_processor (other, PreFader));
			auto control = a->automation_control (Evoral::Parameter (PluginAutomation, 0, 4));
			assert (!Inserts::owns_control (*tracks.back (), *a, control));
			std::unique_ptr<XMLNode> state (&a->get_state ());
			Inserts::preserve_destination (*state, *other);
			assert (!state->child ("Extra")->child ("MixerLabel"));
			assert (!session.save_state (""));
		}
		{
			Session session (*engine, path, "Voice");
			auto route = session.route_by_id (PBD::ID (track));
			assert (route);
			auto a = std::dynamic_pointer_cast<PluginInsert> (route->nth_plugin (0));
			auto b = std::dynamic_pointer_cast<PluginInsert> (route->nth_plugin (1));
			assert (a && b && !route->nth_plugin (2));
			auto const param = Evoral::Parameter (PluginAutomation, 0, 4);
			assert (b->automation_control (param)->id ().to_s () == pinned);
			assert (a->automation_control (param)->id ().to_s () != pinned);
			assert (Inserts::read (*a).text == "Речь <&>_1" && Inserts::read (*a).purpose == "Пики");
			assert (Inserts::read (*b).purpose == "Дыхание" && b->name () == "Final");
			assert (a->extra_xml ("MixerLabel")->property ("future"));
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
	std::cout << "PASS  LV2 labels, linked controls, stale batch, copy, settings, replacement, removal, save guard, reopened IDs\n";
}
