// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone inspection CLI and tests of the C++ API. See automation-3.md.
#include "lab_plugin_policy.h"

#include <cassert>
#include <iostream>
#include <set>
#include <vector>

using Policy = DAWLab::PluginPolicy;
using Host = Policy::Host;
using Status = Policy::Status;
using Args = std::vector<std::string>;

static int
report (Policy const& policy, Status status)
{
	std::cout << "status=" << Policy::name (status) << "\nrevision=" << policy.revision () << '\n';
	return status == Status::Ok ? 0 : 1;
}

static int
usage ()
{
	std::cerr << "usage: policy [--expect REVISION] defaults [field=value ...]\n"
	             "       policy get FORMAT ID | set FORMAT ID field=value ...\n"
	             "       policy decide FORMAT ID [bridge] [wine] [prefix] [windows]\n"
	             "       policy reset defaults | reset all | reset FORMAT ID\n"
	             "fields: host=Auto|InProcess|Bridge wine=PATH prefix=PATH dxvk=true|false vkd3d=true|false\n"
	             "override only: field=inherit. Empty paths select bundled Wine and a dedicated prefix.\n";
	return 2;
}

static void
print_settings (Policy::Settings const& settings)
{
	std::cout << "host=" << Policy::name (settings.host) << "\nwine=" << settings.wine
	          << "\nprefix=" << settings.prefix << "\ndxvk=" << std::boolalpha << settings.dxvk
	          << "\nvkd3d=" << settings.vkd3d << '\n';
}

static int
edit (Policy& policy, Args const& args, bool defaults)
{
	if ((!defaults && args.size () < 4) || (defaults && args.size () < 2)) return usage ();
	auto current = policy.defaults ();
	Policy::Key key;
	Policy::Override over;
	if (defaults) {
		over = {current.host, current.wine, current.prefix, current.dxvk, current.vkd3d};
	} else {
		key = {args[1], args[2]};
		over = policy.get_override (key);
	}
	std::set<std::string> seen;
	for (size_t i = defaults ? 1 : 3; i < args.size (); ++i) {
		auto sep = args[i].find ('=');
		if (sep == std::string::npos) return usage ();
		auto field = args[i].substr (0, sep);
		auto value = args[i].substr (sep + 1);
		if (!seen.insert (field).second) return usage ();
		bool inherit = value == "inherit";
		if (defaults && inherit) return usage ();
		if (field == "host") {
			over.host = Policy::parse_host (value);
			if (!inherit && !over.host) return report (policy, Status::InvalidHost);
		} else if (field == "wine" || field == "prefix") {
			auto& path = field == "wine" ? over.wine : over.prefix;
			if (inherit) path.reset ();
			else path = value;
		} else if (field == "dxvk" || field == "vkd3d") {
			auto& flag = field == "dxvk" ? over.dxvk : over.vkd3d;
			if (inherit) flag.reset ();
			else if (value == "true" || value == "false") flag = value == "true";
			else return usage ();
		} else {
			return usage ();
		}
	}
	auto status = defaults
		? policy.set_defaults ({*over.host, *over.wine, *over.prefix, *over.dxvk, *over.vkd3d})
		: policy.set_override (key, over);
	return report (policy, status == Status::Ok ? policy.save () : status);
}

static int
run (Args args)
{
	std::optional<std::string> expected;
	if (args.size () >= 2 && args[0] == "--expect") {
		expected = args[1];
		args.erase (args.begin (), args.begin () + 2);
	}
	if (args.empty ()) return usage ();
	Policy policy;
	auto status = policy.load ();
	if (status != Status::Ok) return report (policy, status);
	if (expected && policy.revision () != *expected) return report (policy, Status::Conflict);
	auto const& cmd = args[0];
	if (cmd == "defaults" && args.size () == 1) {
		print_settings (policy.defaults ());
		std::cout << "overrides=" << policy.overrides ().size () << '\n';
	} else if (cmd == "defaults" || cmd == "set") {
		return edit (policy, args, cmd == "defaults");
	} else if (cmd == "reset") {
		if (args.size () == 3) status = policy.reset_override ({args[1], args[2]});
		else if (args.size () == 2 && args[1] == "defaults") status = policy.reset_defaults ();
		else if (args.size () == 2 && args[1] == "all") status = policy.reset_all ();
		else return usage ();
		if (status == Status::Ok) status = policy.save ();
	} else if (args.size () >= 3 && (cmd == "decide" || cmd == "get")) {
		Policy::Key key {args[1], args[2]};
		status = Policy::validate (key);
		if (status != Status::Ok) return report (policy, status);
		if (cmd == "get") {
			if (args.size () != 3) return usage ();
			print_settings (policy.effective (key));
			auto over = policy.get_override (key);
			std::cout << "override=" << std::boolalpha << bool (policy.overrides ().count (key))
			          << "\nfields=" << (over.host ? "host " : "") << (over.wine ? "wine " : "")
			          << (over.prefix ? "prefix " : "") << (over.dxvk ? "dxvk " : "") << (over.vkd3d ? "vkd3d" : "") << '\n';
		} else {
			Policy::Runtime runtime;
			for (size_t i = 3; i < args.size (); ++i) {
				if (args[i] == "bridge") runtime.bridge_available = true;
				else if (args[i] == "wine") runtime.wine_available = true;
				else if (args[i] == "prefix") runtime.prefix_available = true;
				else if (args[i] == "windows") runtime.windows = true;
				else return usage ();
			}
			auto decision = policy.resolve (key, runtime);
			status = decision.status;
			print_settings (decision.settings);
			std::cout << "target=" << Policy::name (decision.host) << "\nallowed=" << std::boolalpha
			          << decision.allowed () << "\nwindows=" << decision.windows << '\n';
		}
	} else {
		return usage ();
	}
	return report (policy, status);
}

#ifdef DAWLAB_POLICY_TEST
// This mode is compiled only for the temporary, empty test profile.
static void
test_api ()
{
	Policy a, b;
	Policy::Key key {"Windows_VST", "Ключ"};
	assert (a.save () == Status::NotLoaded && a.reset_all () == Status::NotLoaded);
	assert (!a.resolve (key, {true, true, true}).allowed ());
	assert (a.load () == Status::Ok && b.load () == Status::Ok);
	assert (a.revision () == "missing" && a.revision () == b.revision ());
	assert (a.set_defaults ({Host::Bridge, "/тест/wine", "/путь/ветка", true, true}) == Status::Ok);
	assert (a.set_override (key, {Host::InProcess, "", "", false, false}) == Status::Ok);
	assert (a.save () == Status::Ok);
	assert (b.save () == Status::Conflict);
	assert (b.load () == Status::Ok && b.revision () == a.revision ());
	auto saved = b.get_override (key);
	assert (saved.dxvk && !*saved.dxvk && saved.wine && saved.wine->empty ());
	assert (b.resolve (key, {}).status == Status::BridgeUnavailable);
	assert (b.resolve (key, {true, true, true}).host == Host::Bridge);
	auto old = a.revision ();
	assert (a.save () == Status::Ok && old != a.revision ());
	assert (b.reset_all () == Status::Ok && b.save () == Status::Conflict);
	assert (b.resolve (key, {true, true, true}).status == Status::Conflict);
	assert (b.load () == Status::Ok && b.defaults ().dxvk);
	auto invalid = b.defaults ();
	invalid.host = static_cast<Host> (99);
	assert (b.set_defaults (invalid) == Status::InvalidHost && b.defaults ().host == Host::Bridge);
	assert (Policy::validate (Policy::Key {"LV2", std::string ("a\0b", 3)}) == Status::InvalidKey);
	assert (Policy::validate (Policy::Key {"LV2", "\xff"}) == Status::InvalidKey);
	assert (b.reset_all () == Status::Ok);
	for (int i = 0; i < 1024; ++i) {
		Policy::Override over;
		over.prefix = "/" + std::string (200, 'a') + "/" + std::string (200, 'b');
		over.wine = *over.prefix + *over.prefix;
		assert (b.set_override ({"LV2", std::to_string (i)}, over) == Status::Ok);
	}
	assert (b.set_override (key, saved) == Status::LimitExceeded);
	assert (b.save () == Status::LimitExceeded);
	assert (b.load () == Status::Ok && b.overrides ().size () == 1);
}
#endif

int
main (int argc, char** argv)
{
#ifdef DAWLAB_POLICY_TEST
	if (argc == 2 && std::string (argv[1]) == "--test-api") {
		test_api ();
		return 0;
	}
#endif
	return run (Args (argv + 1, argv + argc));
}
