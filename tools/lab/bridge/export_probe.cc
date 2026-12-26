// SPDX-License-Identifier: GPL-3.0-or-later
// Test-only LV2 proxy. Load the unchanged bridge.so next to this module.
// Observe the port values provided by libardour and print only at cleanup.
#include <lv2/core/lv2.h>

#include <cstdio>
#include <dlfcn.h>
#include <string>

namespace {

struct Probe {
	void* module;
	const LV2_Descriptor* api;
	LV2_Handle handle;
	float* ports[8] {};
	unsigned live = 0;
	unsigned offline = 0;
	unsigned frames = 0;
	unsigned signal = 0;
	unsigned previous = 0;
	unsigned errors = 0;
	unsigned misses = 0;
};

LV2_Handle
instantiate (const LV2_Descriptor*, double rate, const char* path, const LV2_Feature* const* features)
{
	void* module = dlopen ((std::string (path) + "bridge.so").c_str (), RTLD_NOW | RTLD_LOCAL);
	if (!module) {
		return nullptr;
	}
	auto entry = reinterpret_cast<LV2_Descriptor_Function> (dlsym (module, "lv2_descriptor"));
	auto api = entry ? entry (0) : nullptr;
	auto handle = api ? api->instantiate (api, rate, path, features) : nullptr;
	if (!handle) {
		dlclose (module);
		return nullptr;
	}
	return new Probe {module, api, handle};
}

void
connect (LV2_Handle handle, uint32_t port, void* data)
{
	auto& p = *static_cast<Probe*> (handle);
	if (port < 8) {
		p.ports[port] = static_cast<float*> (data);
	}
	p.api->connect_port (p.handle, port, data);
}

void
activate (LV2_Handle handle)
{
	auto& p = *static_cast<Probe*> (handle);
	p.api->activate (p.handle);
	p.previous = 0;
}

void
run (LV2_Handle handle, uint32_t n)
{
	auto& p = *static_cast<Probe*> (handle);
	const bool offline = *p.ports[3] == 1;
	if (offline) {
		// Count input before an in-place run can overwrite it.
		for (uint32_t i = 0; i < n; ++i) {
			p.signal += p.ports[0][i] != 0;
		}
	}
	p.api->run (p.handle, n);
	const auto misses = static_cast<unsigned> (*p.ports[7]);
	if (offline) {
		++p.offline;
		p.frames += n;
		if (*p.ports[2] != .5f || *p.ports[5] != 1024 || *p.ports[6] != 1) {
			++p.errors;
		}
		p.misses += misses - p.previous;
	} else {
		++p.live;
	}
	p.previous = misses;
}

void
cleanup (LV2_Handle handle)
{
	auto p = static_cast<Probe*> (handle);
	std::fprintf (stderr, "D6 probe live=%u offline=%u frames=%u signal=%u errors=%u misses=%u\n",
	              p->live, p->offline, p->frames, p->signal, p->errors, p->misses);
	p->api->cleanup (p->handle);
	dlclose (p->module);
	delete p;
}

const LV2_Descriptor descriptor = {
	"urn:dawlab:bridge-gain", instantiate, connect, activate, run, nullptr, cleanup, nullptr
};

} // namespace

LV2_SYMBOL_EXPORT const LV2_Descriptor*
lv2_descriptor (uint32_t index)
{
	return index == 0 ? &descriptor : nullptr;
}
