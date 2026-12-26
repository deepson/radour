// SPDX-License-Identifier: GPL-3.0-or-later
// Link only the manager's selection helpers. No GTK init, scanner or plugin loads.
#include "../../gtk2_ardour/plugin_manager_ui.cc"
#include "ardour/session.h"

#ifdef NDEBUG
#error Manager host tests require assertions
#endif

struct SyntheticInfo final : PluginInfo {
	SyntheticInfo (PluginType t, const std::string& id)
	{
		name = "Голос <A&B>";
		type = t;
		unique_id = id;
		path = "/synthetic/bundle";
	}

	PluginPtr load (ARDOUR::Session&) override { std::abort (); }
	std::vector<ARDOUR::Plugin::PresetRecord> get_presets (bool) const override { std::abort (); }
};

int
main ()
{
	ARDOUR::setup_enum_writer ();
	assert (!host_target ({}, {}).available ());
	const std::string id = "001:Ю/тест";
	const std::map<PluginType, std::string> formats = {
		{ AudioUnit, "AudioUnit" }, { LADSPA, "LADSPA" }, { LV2, "LV2" },
		{ Windows_VST, "Windows_VST" }, { LXVST, "LXVST" }, { MacVST, "MacVST" },
		{ Lua, "Lua" }, { VST3, "VST3" }
	};
	for (const auto& pair : formats) {
		auto info = std::make_shared<SyntheticInfo> (pair.first, id);
		auto scan = std::make_shared<PluginScanLogEntry> (pair.first, info->path);
		scan->add (info);
		auto target = host_target (scan, info);
		assert (target.available ());
		assert (target.key.first == pair.second && target.key.second == id);
		assert (target.label == info->name);
		assert (target.hint.find (id) != std::string::npos);
		info->name.clear ();
		info->unique_id.clear ();
		scan->reset ();
		assert (target.label == "Голос <A&B>" && target.key.second == id);
		assert (!host_target (scan, info).available ());
	}
	// Never derive a policy key from a grouped VST scan or a display label.
	assert (plugin_type (Windows_VST) == plugin_type (LXVST));
	auto vst = std::make_shared<SyntheticInfo> (Windows_VST, "0002");
	auto grouped = std::make_shared<PluginScanLogEntry> (LXVST, vst->path);
	grouped->add (vst);
	assert (host_target (grouped, vst).key == DAWLab::PluginPolicy::Key ("Windows_VST", "0002"));

	auto first = std::make_shared<SyntheticInfo> (VST3, "1");
	auto second = std::make_shared<SyntheticInfo> (VST3, "2");
	auto refreshed = std::make_shared<SyntheticInfo> (VST3, "2");
	auto scan = std::make_shared<PluginScanLogEntry> (VST3, first->path);
	scan->add (first);
	scan->add (second);
	assert (!same_plugin (first, second));
	assert (same_plugin (second, refreshed));
	assert (!same_plugin (first, std::make_shared<SyntheticInfo> (LXVST, "1")));
	assert (same_plugin ({}, {}) && !same_plugin ({}, first) && !same_plugin (first, {}));
	assert (!host_target (scan, {}).available ());
	assert (!host_target ({}, first).available ());
	for (const auto& bad : { std::string (" "), std::string ("x\ny"), std::string (1025, 'x') }) {
		assert (!host_target (scan, std::make_shared<SyntheticInfo> (VST3, bad)).available ());
	}
	std::unique_ptr<XMLNode> state (&scan->state ());
	auto stale = std::make_shared<PluginScanLogEntry> (*state);
	assert (!stale->recent () && !host_target (stale, second).available ());
	using Scan = PluginScanLogEntry;
	for (auto flag : { Scan::New, Scan::Updated, Scan::Error, Scan::Incompatible, Scan::TimeOut, Scan::Blacklisted }) {
		scan->set_result (flag);
		auto target = host_target (scan, first);
		assert (!target.available () && !target.hint.empty ());
	}
	scan->set_result (Scan::OK);
	assert (host_target (scan, second).key.second == "2");
}
