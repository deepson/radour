// SPDX-License-Identifier: GPL-3.0-or-later
// Native path discovery only. No Wine, PE or real libyabridge-* host library.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>

#ifdef MARKER
__attribute__((constructor)) static void
selected ()
{
	Dl_info info {};
	if (!dladdr (reinterpret_cast<void*> (&selected), &info)) {
		std::_Exit (2);
	}
	std::printf ("selected=%s\n", info.dli_fname);
	std::fflush (stdout);
	std::_Exit (0); // Stop at the first library lookup, before any host API.
}
#else
int
main (int argc, char** argv)
{
	if (argc != 2) return 2;
	void* module = dlopen ("/scan/chain.so", RTLD_NOW | RTLD_LOCAL);
	if (!module) {
		std::fprintf (stderr, "%s\n", dlerror ());
		return 2;
	}
	if (!std::strcmp (argv[1], "vst2")) {
		using Callback = intptr_t (*) (void*, int32_t, int32_t, intptr_t, void*, float);
		auto entry = reinterpret_cast<void* (*) (Callback)> (dlsym (module, "VSTPluginMain"));
		if (!entry) return 2;
		entry ([] (void*, int32_t, int32_t, intptr_t, void*, float) -> intptr_t { return 0; });
	} else {
		auto entry = reinterpret_cast<bool (*) (void*)> (dlsym (module, "ModuleEntry"));
		if (!entry) return 2;
		entry (module);
	}
	return 42; // No marker reached.
}
#endif
