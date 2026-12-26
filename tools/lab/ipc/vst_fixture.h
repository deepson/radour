// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include "vst_adapter.h"

#include <algorithm>
#include <cerrno>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <new>
#include <sched.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>
#include <vector>

namespace LabFixture {
using namespace LabVst;
using namespace Steinberg;
using namespace Steinberg::Vst;
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;
#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit (1); } } while (0)

struct Page {
	Bus bus;
	alignas (64) std::atomic<uint64_t> stop {0}, hold {0}, entered {0}, reject {0};
	// Test instrumentation only. Published by the same ring.done release.
	ProcessContext context {};
	double last_ppq = 0;
	uint64_t calls = 0;
};

// One synthetic monophonic voice. Step automation, CC1 and transport gate
// intentionally affect different terms of the audio oracle.
struct Synth {
	Page& page;
	uint64_t epoch = 0;
	float gain = 1, cc = 0, voice = 0;
	int32 id = -1;
	int channel = -1, pitch = -1;

	bool process (ProcessData& d, uint64_t generation)
	{
		if (generation != epoch) {
			epoch = generation;
			voice = cc = 0;
			gain = 1;
			channel = pitch = id = -1;
		}
		auto& ctx = *d.processContext;
		page.context = ctx;
		++page.calls;
		auto& notes = *d.inputEvents;
		auto& changes = *d.inputParameterChanges;
		int32 current[queues] {};
		IParamValueQueue* params[queues] {};
		IParamValueQueue* out[queues] {};
		for (int32 j = 0; j < changes.getParameterCount (); ++j) {
			params[j] = changes.getParameterData (j);
			int32 index;
			out[j] = d.outputParameterChanges->addParameterData (params[j]->getParameterId (), index);
			if (!out[j]) return false;
		}
		int32 next = 0;
		Event e {};
		if (notes.getEventCount () && notes.getEvent (0, e) != kResultOk) return false;
		for (int32 i = 0; i < d.numSamples; ++i) {
			for (int32 j = 0; j < changes.getParameterCount (); ++j) {
				auto& q = *params[j];
				if (current[j] >= q.getPointCount ()) continue;
				int32 at;
				double value;
				if (q.getPoint (current[j], at, value) != kResultOk) return false;
				if (at != i) continue;
				++current[j];
				auto param = q.getParameterId ();
				if (param == gain_id) gain = float (value);
				if (param == cc_base + 1) {
					cc = float (value);
					Event controller {};
					controller.type = Event::kLegacyMIDICCOutEvent;
					controller.sampleOffset = i;
					controller.midiCCOut = {1, 0, int8 (value * 127 + .5), 0};
					if (d.outputEvents->addEvent (controller) != kResultOk) return false;
				}
				int32 index;
				if (out[j]->addPoint (i, value, index) != kResultOk) return false;
			}
			while (next < notes.getEventCount () && e.sampleOffset == i) {
				page.last_ppq = e.ppqPosition;
				if (e.type == Event::kNoteOnEvent) {
					id = e.noteOn.noteId;
					channel = e.noteOn.channel;
					pitch = e.noteOn.pitch;
					voice = e.noteOn.velocity;
				} else if (e.type == Event::kNoteOffEvent && e.noteOff.channel == channel &&
				           e.noteOff.pitch == pitch && (e.noteOff.noteId == -1 || e.noteOff.noteId == id)) {
					voice = 0;
				}
				if (d.outputEvents->addEvent (e) != kResultOk) return false;
				if (++next < notes.getEventCount () && notes.getEvent (next, e) != kResultOk) return false;
			}
			float signal = ctx.state & ProcessContext::kPlaying ? voice + cc * .25f : 0.f;
			for (unsigned c = 0; c < 2; ++c) {
				d.outputs[0].channelBuffers32[c][i] = d.inputs[0].channelBuffers32[c][i] * gain + signal;
			}
		}
		// Freeze after consuming events but before publishing audio.
		if (page.hold.load ()) {
			page.entered.store (1);
			while (page.hold.load () && !page.stop.load ()) sched_yield ();
		}
		return !page.reject.load ();
	}
};

struct Host {
	Page* page;
	pid_t child;
	Host ()
	{
		void* p = mmap (nullptr, sizeof (Page), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
		CHECK (p != MAP_FAILED);
		std::memset (p, 0, sizeof (Page));
		page = new (p) Page {};
		auto parent = getpid ();
		child = fork ();
		CHECK (child >= 0);
		if (!child) {
			if (prctl (PR_SET_PDEATHSIG, SIGKILL) || getppid () != parent) _exit (1);
			Synth synth {*page};
			Adapter::Receiver worker (page->bus, [] (ProcessData& d, uint64_t gen, void* context) noexcept {
				return static_cast<Synth*> (context)->process (d, gen);
			}, &synth);
			unsigned idle = 0;
			while (!page->stop.load (std::memory_order_relaxed)) {
				if (worker.step ()) idle = 0;
				else if (++idle == 4096) { idle = 0; sched_yield (); }
			}
			_exit (0);
		}
	}
	void stop (bool crash)
	{
		if (crash) CHECK (child > 0 && !kill (child, SIGKILL));
		else page->stop.store (1);
		int status;
		CHECK (waitpid (child, &status, 0) == child);
		CHECK (crash ? WIFSIGNALED (status) && WTERMSIG (status) == SIGKILL
		             : WIFEXITED (status) && WEXITSTATUS (status) == 0);
		child = -1;
	}
	~Host ()
	{
		if (child > 0) stop (false);
		page->~Page ();
		CHECK (!munmap (page, sizeof (Page)));
	}
};

template <typename Predicate>
void await (Predicate ready)
{
	auto until = Clock::now () + 2s;
	for (unsigned i = 0; !ready (); ++i) {
		if ((i & 4095) == 4095) {
			CHECK (Clock::now () < until);
			sched_yield ();
		}
	}
}

} // namespace LabFixture
