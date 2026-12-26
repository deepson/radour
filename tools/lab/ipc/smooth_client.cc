// SPDX-License-Identifier: GPL-3.0-or-later
#include "smooth_client.h"

#include <cstring>

namespace LabIPC {

static bool
supported (unsigned n) noexcept
{
	return n >= 32 && n <= max_frames;
}

bool
SmoothClient::configure (Path requested, unsigned frames) noexcept
{
	if (!supported (frames)) return false;
	if (path == requested && frames == quantum) return true;
	// Never silently drop a pending export on a graph change.
	if (path == Path::Offline && client->pending ()) return false;
	reset ();
	quantum = frames;
	path = requested;
	return true;
}

void
SmoothClient::reset () noexcept
{
	client->reset ();
	++epoch;
	handoff = Pop::Empty;
	failed = false;
	slots[0].bypass = slots[1].bypass = false;
	slots[0].status = slots[1].status = Pop::Empty;
	next = 0;
	after_dry = false;
}

bool
SmoothClient::replace_live (Client& replacement) noexcept
{
	if (path == Path::Offline || replacement.pending () || &replacement == client) return false;
	// Retire the last deadline in the old mapping now, emit it on its
	// original tick. Keep the lookahead packet and fade history intact.
	if (client->pending ()) {
		handoff = client->pop (slots[next].reply);
	}
	client = &replacement;
	++epoch;
	return true;
}

Pop
SmoothClient::receive (Block& output) noexcept
{
	if (handoff == Pop::Empty) return client->pop (output);
	if (&output != &slots[next].reply) copy_block (output, slots[next].reply);
	auto status = handoff;
	handoff = Pop::Empty;
	return status;
}

bool
SmoothClient::submit (Block const& input) noexcept
{
	if (path != Path::Offline || failed || client->pending ()) return false;
	if (!supported (quantum) || input.channels != 2 || input.frames > quantum ||
	    client->push (input) != Push::Sent) {
		cancel (); // includes a full ring left over from live processing
		return false;
	}
	return true;
}

SmoothClient::Export
SmoothClient::collect (Block& output) noexcept
{
	if (path != Path::Offline || failed || !client->pending ()) return Export::Failed;
	if (!client->ready ()) return Export::Pending;
	// A rejected pop writes dry into its destination. Keep that private.
	if (client->pop (slots[0].reply) != Pop::Wet) {
		cancel ();
		return Export::Failed;
	}
	copy_block (output, slots[0].reply);
	return Export::Complete;
}

void
SmoothClient::cancel () noexcept
{
	if (path == Path::Offline && !failed) {
		reset ();
		failed = true;
	}
}

static void
silence (Block& output, unsigned frames) noexcept
{
	output.frames = frames;
	output.channels = 2;
	output.count = 0;
	for (unsigned c = 0; c < 2; ++c) {
		std::memset (output.audio[c], 0, frames * sizeof (float));
	}
}

// Unity-sum smoothstep, at most 32 intervals. Iterate inward from either edge.
// Never mix unrelated samples or extrapolate a missing DSP response.
static void
edge (Block& out, Block const& dry, bool tail) noexcept
{
	unsigned const width = out.frames < 2 * SmoothClient::fade ? out.frames / 2 : SmoothClient::fade;
	for (unsigned j = 0; j < width; ++j) {
		float const t = float (j) / width;
		float const wet = t * t * (3.f - 2.f * t);
		unsigned const i = tail ? out.frames - 1 - j : j;
		for (unsigned c = 0; c < 2; ++c) {
			auto& y = out.audio[c][i];
			float const x = dry.audio[c][i];
			if (!j) {
				y = x;
			} else if (x != y) {
				y = (1.f - wet) * x + wet * y;
			}
		}
	}
}

SmoothClient::Result
SmoothClient::tick (Block const* input, bool bypass, Block& output) noexcept
{
	if (path == Path::Offline || !supported (quantum) ||
	    (input && (input == &output || input->channels != 2 || input->frames != quantum || !valid (*input)))) {
		return {false, Pop::Empty};
	}
	if (path == Path::Live) {
		auto& last = slots[0];
		auto status = receive (output);
		if (status == Pop::Empty) {
			silence (output, quantum);
		} else if (last.bypass && status == Pop::Wet) {
			copy_block (output, last.dry);
		}
		last.bypass = input && bypass;
		if (input) {
			if (bypass) copy_block (last.dry, *input);
			client->push (*input);
		}
		return {true, status};
	}

	auto& ahead = slots[next];       // submitted one tick ago
	auto& due = slots[next ^ 1];     // submitted two ticks ago
	ahead.status = receive (ahead.reply);
	if (due.status == Pop::Empty) {
		silence (output, quantum);
	} else if (due.wet ()) {
		copy_block (output, due.reply);
		if (after_dry) {
			edge (output, due.dry, false);
		}
		if (ahead.status != Pop::Empty && !ahead.wet ()) {
			edge (output, due.dry, true);
		}
	} else {
		copy_block (output, due.dry);
	}
	after_dry = due.status != Pop::Empty && !due.wet ();
	auto const status = due.status;
	due.status = Pop::Empty;
	if (input) {
		// At most one outstanding deadline, retired above. DryOnly has
		// exactly the same duration as a sent request.
		copy_block (due.dry, *input);
		due.bypass = bypass;
		client->push (*input);
	}
	next ^= 1;
	return {true, status};
}

} // namespace LabIPC
