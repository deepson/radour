// SPDX-License-Identifier: GPL-3.0-or-later
// Native mono LADSPA peak compressor. No dependency on Ardour or LV2.
#include "ardour/ladspa.h"
#include "layout.h"

#include <algorithm>
#include <cmath>
#include <csignal>
#include <new>

namespace {
using namespace Voice;

struct Compressor {
	float rate;
	float* port[Ports] {};
	float peak = 0;
	bool first = true;
};

LADSPA_Handle
instantiate (const LADSPA_Descriptor*, unsigned long rate)
{
	return rate >= 8000 && rate <= 192000 ? new (std::nothrow) Compressor {float (rate)} : nullptr;
}

void
connect (LADSPA_Handle h, unsigned long port, float* value)
{
	static_cast<Compressor*> (h)->port[port] = value;
}

void
activate (LADSPA_Handle h)
{
	static_cast<Compressor*> (h)->first = true;
}

void
run (LADSPA_Handle h, unsigned long count)
{
	auto& c = *static_cast<Compressor*> (h);
	const auto p = c.port;
	const float threshold = *p[Threshold];
	const float ratio = *p[Ratio];
	const float decay = 1.f - 1000.f / (c.rate * *p[Release]);
	if (c.first) {
		c.peak = *p[Seed];
		c.first = false;
	}
#ifdef D6_INJECT
	// Only in the separately compiled negative-test fixture.
	if (ratio == 19.f) {
		std::raise (SIGSTOP);
	} else if (ratio == 20.f) {
		std::raise (SIGABRT);
	}
#endif
	for (unsigned long i = 0; i < count; ++i) {
		const float x = p[Input][i];
		c.peak = std::max (std::fabs (x), c.peak * decay);
		if (c.peak < 1e-20f) {
			c.peak = 0;
		}
		float gain = 1;
		if (c.peak > threshold && ratio > 1) {
			gain = (threshold + (c.peak - threshold) / ratio) / c.peak;
		}
		p[Output][i] = x * gain;
	}
	*p[Peak] = c.peak;
}

void cleanup (LADSPA_Handle h) { delete static_cast<Compressor*> (h); }

constexpr auto audio_in = LADSPA_PORT_AUDIO | LADSPA_PORT_INPUT;
constexpr auto audio_out = LADSPA_PORT_AUDIO | LADSPA_PORT_OUTPUT;
constexpr auto in = LADSPA_PORT_CONTROL | LADSPA_PORT_INPUT;
constexpr auto out = LADSPA_PORT_CONTROL | LADSPA_PORT_OUTPUT;
const LADSPA_PortDescriptor ports[] = {audio_in, audio_out, in, in, in, in, out};
const char* const names[] = {"Input", "Output", "Threshold", "Ratio", "Release (ms)", "Initial peak", "Peak"};
constexpr auto bounded = LADSPA_HINT_BOUNDED_BELOW | LADSPA_HINT_BOUNDED_ABOVE;
const LADSPA_PortRangeHint hints[] = {
	{}, {}, {bounded, low[0], high[0]}, {bounded, low[1], high[1]}, {bounded, low[2], high[2]},
	{bounded | LADSPA_HINT_DEFAULT_0, 0, limit}, {bounded, 0, limit}
};
const LADSPA_Descriptor descriptor = {
	uid, label, 0, "DAW Lab peak compressor", "DAW Lab", "GPL-3.0-or-later",
	Ports, ports, names, hints, nullptr, instantiate, connect, activate, run,
	nullptr, nullptr, nullptr, cleanup
};
} // namespace

extern "C" const LADSPA_Descriptor*
ladspa_descriptor (unsigned long index)
{
	return index == 0 ? &descriptor : nullptr;
}
