// SPDX-License-Identifier: GPL-3.0-or-later
// Private LADSPA fixture. Only the child loads this shared object.
#include "ardour/ladspa.h"

#include <cstdlib>
#include <new>

namespace {

struct Gain {
	float* ports[3];
#ifdef BRIDGE_TEST_NODE
	unsigned index;
#endif
};

LADSPA_Handle
instantiate (const LADSPA_Descriptor*, unsigned long)
{
	auto gain = new (std::nothrow) Gain {};
#ifdef BRIDGE_TEST_NODE
	static unsigned count = 0;
	if (gain) {
		gain->index = ++count;
	}
#endif
	return gain;
}

void
connect (LADSPA_Handle handle, unsigned long port, float* buffer)
{
	static_cast<Gain*> (handle)->ports[port] = buffer;
}

void
run (LADSPA_Handle handle, unsigned long count)
{
#ifdef BRIDGE_TEST_ABORT
	// Separate negative-test build. Never part of the LV2 bundle.
	std::abort ();
#endif
	auto p = static_cast<Gain*> (handle)->ports;
#ifdef BRIDGE_TEST_NODE
	if (static_cast<Gain*> (handle)->index == 2 && *p[2] == .125f) {
		std::abort ();
	}
#endif
	for (unsigned long i = 0; i < count; ++i) {
		p[1][i] = p[0][i] * *p[2];
	}
}

void
cleanup (LADSPA_Handle handle)
{
	delete static_cast<Gain*> (handle);
}

const LADSPA_PortDescriptor ports[] = {
	LADSPA_PORT_AUDIO | LADSPA_PORT_INPUT,
	LADSPA_PORT_AUDIO | LADSPA_PORT_OUTPUT,
	LADSPA_PORT_CONTROL | LADSPA_PORT_INPUT
};
const char* const names[] = {"Input", "Output", "Gain"};
const LADSPA_PortRangeHint hints[] = {
	{}, {}, {LADSPA_HINT_BOUNDED_BELOW | LADSPA_HINT_BOUNDED_ABOVE | LADSPA_HINT_DEFAULT_1, 0, 4}
};
const LADSPA_Descriptor descriptor = {
	0xfad006, "dawlab_gain", 0, "DAW Lab test gain", "DAW Lab", "GPL-3.0-or-later",
	3, ports, names, hints, nullptr, instantiate, connect, nullptr, run,
	nullptr, nullptr, nullptr, cleanup
};

} // namespace

extern "C" const LADSPA_Descriptor*
ladspa_descriptor (unsigned long index)
{
	return index == 0 ? &descriptor : nullptr;
}
