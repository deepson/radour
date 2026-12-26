// SPDX-License-Identifier: GPL-3.0-or-later
// Private LADSPA test fixture. Never install this fault-injection module.
#include "ardour/ladspa.h"

#include <csignal>
#include <cstdlib>
#include <new>

namespace {
struct Instance {
	float* ports[7];
	bool active;
};

LADSPA_Handle
create (const LADSPA_Descriptor*, unsigned long rate)
{
	return rate == 48000 ? new (std::nothrow) Instance {} : nullptr;
}

void connect (LADSPA_Handle h, unsigned long port, float* value) { static_cast<Instance*> (h)->ports[port] = value; }
void activate (LADSPA_Handle h) { static_cast<Instance*> (h)->active = true; }
void deactivate (LADSPA_Handle h) { static_cast<Instance*> (h)->active = false; }

void
cleanup (LADSPA_Handle h)
{
	auto* instance = static_cast<Instance*> (h);
	if (instance->active) {
		std::abort ();
	}
	delete instance;
}

void
run (LADSPA_Handle h, unsigned long frames)
{
	auto* instance = static_cast<Instance*> (h);
	auto p = instance->ports;
	if (!instance->active || *p[6] == 1.f) {
		std::abort ();
	}
	if (*p[6] == 2.f) {
		std::raise (SIGSTOP);
	}
	float const gain = *p[4], bias = *p[5];
	for (unsigned long i = 0; i < frames; ++i) {
		p[2][i] = p[0][i] * gain + bias;
		p[3][i] = p[1][i] * gain - bias;
	}
}

constexpr auto in = LADSPA_PORT_INPUT | LADSPA_PORT_AUDIO;
constexpr auto out = LADSPA_PORT_OUTPUT | LADSPA_PORT_AUDIO;
constexpr auto control = LADSPA_PORT_INPUT | LADSPA_PORT_CONTROL;
const LADSPA_PortDescriptor ports[] = {in, in, out, out, control, control, control};
const char* const names[] = {"L", "R", "Out L", "Out R", "Gain", "Bias", "Fault (test only)"};
const LADSPA_PortRangeHint hints[7] {};
const LADSPA_Descriptor effect = {
	0xfad407, "lab_ipc_affine", 0, "DAW Lab IPC test fixture", "DAW Lab", "GPL-3.0-or-later",
	7, ports, names, hints, nullptr, create, connect, activate, run, nullptr, nullptr, deactivate, cleanup
};
} // namespace

extern "C" const LADSPA_Descriptor*
ladspa_descriptor (unsigned long index)
{
	return index ? nullptr : &effect;
}
