// SPDX-License-Identifier: GPL-3.0-or-later
// Offline copy accounting. Pipes wake one worker at a time, never carry DSP data.
#include "vst_adapter.h"

#include <algorithm>
#include <array>
#include <cerrno>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <new>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>

namespace {
using namespace LabVst;
using namespace Steinberg;
using namespace Steinberg::Vst;
using Block = LabIPC::Block;
#define CHECK(x) do { if (!(x)) { std::fprintf (stderr, "FAIL line %d: %s\n", __LINE__, #x); std::exit (1); } } while (0)

constexpr unsigned cuts[] = {17, 31, 63, 127};
constexpr unsigned limit = 4;
constexpr unsigned lengths[] = {1, 16, 17, 18, 30, 31, 32, 33, 62, 63, 64, 65, 126, 127, 128, 129,
                                255, 256, 257, 511, 512, 513, 1023, 1024, 7};
enum class Layout { Private, Relay, Group };
constexpr const char* names[] = {"private", "relay", "group"};

struct Counts {
	uint64_t audio_bytes = 0, event_bytes = 0, calls = 0;

	void move (Block& dst, Bank& bank, Block const& src, Bank const& data)
	{
		auto copy = [&] (void* to, void const* from, size_t bytes, uint64_t& total) {
			if (!bytes) return;
			std::memcpy (to, from, bytes);
			total += bytes;
			++calls;
		};
		dst.channels = src.channels;
		dst.frames = src.frames;
		dst.count = 0;
		for (unsigned c = 0; c < src.channels; ++c) {
			copy (dst.audio[c], src.audio[c], src.frames * sizeof (float), audio_bytes);
		}
		bank.clear ();
		bank.count = data.count;
		bank.used = data.used;
		copy (bank.notes, data.notes, data.count * sizeof (Note), event_bytes);
		for (unsigned j = 0; j < data.used; ++j) {
			auto& a = bank.params[j];
			auto& b = data.params[j];
			a.id = b.id;
			a.count = b.count;
			copy (a.offsets, b.offsets, b.count * sizeof (uint16_t), event_bytes);
			copy (a.values, b.values, b.count * sizeof (double), event_bytes);
		}
	}
};

struct Material {
	Block audio;
	Bank data;
};

struct Page {
	alignas (64) std::atomic<uint64_t> request {0};
	alignas (64) std::atomic<uint64_t> done {0};
	uint64_t generation, ticket;
	unsigned stage, crash, calls;
	Transport clock;
	Block audio;
	Bank banks[2]; // one read-only and one written directly by the current node
};

struct Node {
	unsigned index;
	float gain = 1.f, cc = 0.f;
	int key = 0, held = -1;
	int64_t cursor;

	bool process (ProcessData& d)
	{
		auto const& ctx = *d.processContext;
		if (ctx.projectTimeSamples != cursor || !(ctx.state & ProcessContext::kPlaying) ||
		    ctx.tempo != 120 || ctx.sampleRate != 48000 || std::abs (ctx.projectTimeMusic - cursor / 24000.) > 1e-12 ||
		    d.numSamples < 1 || unsigned (d.numSamples) > cuts[index]) return false;
		cursor += d.numSamples;
		auto& events_in = *d.inputEvents;
		auto& changes = *d.inputParameterChanges;
		int32 next = 0, positions[queues] {};
		IParamValueQueue* params[queues] {};
		IParamValueQueue* feedback[queues] {};
		for (int32 j = 0; j < changes.getParameterCount (); ++j) {
			params[j] = changes.getParameterData (j);
			if (!params[j] || !params[j]->getPointCount ()) return false;
			int32 slot;
			feedback[j] = d.outputParameterChanges->addParameterData (params[j]->getParameterId (), slot);
			if (!feedback[j] || slot != j) return false;
		}
		Event e {};
		if (events_in.getEventCount () && events_in.getEvent (0, e) != kResultOk) return false;
		for (int32 i = 0; i < d.numSamples; ++i) {
			for (int32 j = 0; j < changes.getParameterCount (); ++j) {
				auto& q = *params[j];
				if (positions[j] >= q.getPointCount ()) continue;
				int32 at;
				double v;
				if (q.getPoint (positions[j], at, v) != kResultOk || at < i || at >= d.numSamples) return false;
				if (i != at) continue;
				if (q.getParameterId () == gain_id + index) {
					gain = float (v);
					v *= .5; // tag this node's feedback exactly once
				}
				if (q.getParameterId () == cc_base + 1) cc = float (v);
				int32 written;
				if (feedback[j]->addPoint (i, v, written) != kResultOk || written != positions[j]++) return false;
			}
			while (next < events_in.getEventCount () && e.sampleOffset == i) {
				if (std::abs (e.ppqPosition - (ctx.projectTimeSamples + i) / 24000.) > 1e-12) return false;
				if (e.type == Event::kNoteOnEvent) {
					held = e.noteOn.noteId;
					key = e.noteOn.pitch;
					e.noteOn.pitch += index + 1;
				} else if (e.type == Event::kNoteOffEvent) {
					if (held != e.noteOff.noteId || key != e.noteOff.pitch) return false;
					held = -1;
					key = 0;
					e.noteOff.pitch += index + 1;
				} else return false;
				if (d.outputEvents->addEvent (e) != kResultOk) return false;
				if (++next < events_in.getEventCount () && events_in.getEvent (next, e) != kResultOk) return false;
			}
			for (int32 c = 0; c < d.inputs->numChannels; ++c) {
				float x = d.inputs->channelBuffers32[c][i];
				d.outputs->channelBuffers32[c][i] = x * gain + (key * (c + 1) + cc * (index + 1)) / 4096.f;
			}
		}
		return next == events_in.getEventCount ();
	}

	bool run (Page& p)
	{
		auto& b = p.audio;
		auto& input = p.banks[index & 1];
		auto& output = p.banks[1 - (index & 1)];
		if (p.stage != index || !LabIPC::valid (b) || !input.valid (b.frames, true)) return false;
		output.clear ();
		cursor = p.clock.sample;
		for (unsigned start = 0; start < b.frames; start += cuts[index]) {
			auto n = std::min (cuts[index], b.frames - start);
			if (!Adapter::run_slice (p.clock, b, input, output, start, n, p.generation,
			                         [] (ProcessData& d, uint64_t, void* node) noexcept {
				                         return static_cast<Node*> (node)->process (d);
			                         }, this)) return false;
			++p.calls;
			if (p.crash == index) _exit (73); // partially written in-place output
		}
		++p.stage;
		return cursor == p.clock.sample + b.frames && output.valid (b.frames, true);
	}
};

int read_byte (int fd)
{
	uint8_t value = 0;
	ssize_t n;
	do { n = read (fd, &value, 1); } while (n < 0 && errno == EINTR);
	CHECK (n >= 0);
	return n ? value : -1;
}

void send_byte (int fd, uint8_t value)
{
	ssize_t n;
	do { n = write (fd, &value, 1); } while (n < 0 && errno == EINTR);
	CHECK (n == 1);
}

struct Host {
	pid_t pid = -1;
	int send, receive;
	Page* page;

	void start (Page* mapping, unsigned first, unsigned count, uint64_t epoch)
	{
		page = mapping;
		int wake[2], ack[2];
		CHECK (!pipe (wake) && !pipe (ack));
		auto parent = getpid ();
		pid = fork ();
		CHECK (pid >= 0);
		if (!pid) {
			if (prctl (PR_SET_PDEATHSIG, SIGKILL) || getppid () != parent) _exit (1);
			close (wake[1]);
			close (ack[0]);
			Node nodes[limit] {};
			for (unsigned j = 0; j < count; ++j) nodes[j].index = first + j;
			uint64_t previous = 0;
			while (read_byte (wake[0]) == 1) {
				auto tag = page->request.load (std::memory_order_acquire);
				if (!tag || page->ticket <= previous || page->generation != epoch) _exit (2);
				previous = page->ticket;
				for (unsigned j = 0; j < count; ++j) if (!nodes[j].run (*page)) _exit (3);
				page->done.store (tag, std::memory_order_release);
				send_byte (ack[1], 1);
			}
			_exit (0);
		}
		close (wake[0]);
		close (ack[1]);
		send = wake[1];
		receive = ack[0];
	}

	bool dispatch (uint64_t tag)
	{
		page->request.store (tag, std::memory_order_release);
		send_byte (send, 1);
		if (read_byte (receive) < 0) return false;
		return page->done.load (std::memory_order_acquire) == tag;
	}

	void stop (bool crashed)
	{
		if (!crashed) send_byte (send, 0);
		int status;
		CHECK (waitpid (pid, &status, 0) == pid && WIFEXITED (status));
		CHECK (WEXITSTATUS (status) == (crashed ? 73 : 0));
		close (send);
		close (receive);
		pid = -1;
	}
};

struct Graph {
	Layout layout;
	unsigned depth, processes, mappings;
	Host hosts[limit];
	Page* pages[limit];
	uint64_t last = 0, epoch = 0, token = 0, wakeups = 0, calls = 0;
	unsigned dead = limit;
	Counts edges, between;

	Graph (Layout l, unsigned d)
		: layout (l), depth (d), processes (l == Layout::Group ? 1 : d), mappings (l == Layout::Private ? d : 1)
	{
		CHECK (d && d <= limit);
		start ();
	}
	~Graph () { stop (); }

	void start ()
	{
		++epoch;
		for (unsigned j = 0; j < processes; ++j) {
			auto m = mappings == 1 ? 0 : j;
			if (!j || m) {
				void* ptr = mmap (nullptr, sizeof (Page), PROT_READ | PROT_WRITE,
				                  MAP_SHARED | MAP_ANONYMOUS, -1, 0);
				CHECK (ptr != MAP_FAILED);
				pages[m] = new (ptr) Page {};
			}
			hosts[j].start (pages[m], j, processes == 1 ? depth : 1, epoch);
			// A later private worker must not inherit its predecessors' mappings.
			if (mappings > 1) CHECK (!madvise (pages[m], sizeof (Page), MADV_DONTFORK));
		}
		dead = limit;
	}

	void stop ()
	{
		for (unsigned j = 0; j < processes; ++j) hosts[j].stop (j == dead);
		for (unsigned j = 0; j < mappings; ++j) {
			pages[j]->~Page ();
			CHECK (!munmap (pages[j], sizeof (Page)));
		}
	}

	void recover ()
	{
		CHECK (dead != limit);
		stop ();
		start (); // all stateful nodes start the same generation
	}

	// dst is private sink storage. Publish nothing from a broken chain.
	bool render (uint64_t ticket, int64_t sample, Material const& src, Material& dst, unsigned crash = limit)
	{
		if (ticket <= last) return false;
		last = ticket; // also consume attempts during an outage
		if (dead != limit) return false;
		auto* prev = &src.audio;
		auto* events_in = &src.data;
		auto frames = src.audio.frames;
		CHECK (LabIPC::valid (*prev) && events_in->valid (frames, true));
		for (unsigned j = 0; j < processes; ++j) {
			auto& p = *hosts[j].page;
			if (!j || mappings > 1) {
				p.clock = {sample, 48000, 120, sample / 24000., 4, 4, true, false};
				p.stage = j;
				p.generation = epoch;
				p.ticket = ticket;
				p.crash = crash;
				(j ? between : edges).move (p.audio, p.banks[j & 1], *prev, *events_in);
			}
			p.calls = 0;
			++wakeups;
			if (!hosts[j].dispatch (++token)) {
				dead = j;
				return false;
			}
			CHECK (p.ticket == ticket && p.generation == epoch && p.clock.sample == sample);
			CHECK (p.stage == (processes == 1 ? depth : j + 1));
			CHECK (p.audio.frames == frames && p.audio.channels == src.audio.channels);
			calls += p.calls;
			prev = &p.audio;
			events_in = &p.banks[p.stage & 1];
		}
		edges.move (dst.audio, dst.data, *prev, *events_in);
		return true;
	}
};

void make_input (Material& src, unsigned frames, unsigned channels, unsigned depth, unsigned seq)
{
	auto& audio = src.audio;
	audio.channels = channels;
	audio.frames = frames;
	audio.count = 0;
	src.data.clear ();
	Input in {&audio, &src.data};
	for (unsigned c = 0; c < channels; ++c) {
		for (unsigned i = 0; i < frames; ++i) {
			audio.audio[c][i] = (int ((seq * 7 + c * 19 + i * 31) % 127) - 63) / 256.f;
		}
	}
	// The first and last samples and both sides of each node boundary
	// carry a channel-specific impulse and a distinct MIDI marker.
	unsigned key = 0;
	int32 id = -1;
	for (unsigned i = 0; i < frames; ++i) {
		bool mark = !i || i == 1 || i + 1 == frames;
		for (unsigned j = 0; j < depth; ++j) {
			mark |= i + 1 == cuts[j] || i == cuts[j] || i == cuts[j] + 1;
		}
		if (!mark) continue;
		for (unsigned c = 0; c < channels; ++c) audio.audio[c][i] = (c + 1) / 8.f;
		if (id >= 0) CHECK (in.midi (i, 0x8f, key, 64, id));
		key = 32 + (i + seq) % 48;
		id = int32 (seq * 2048 + i);
		CHECK (in.midi (i, 0x9f, key, 127, id));
		if (i + 1 == frames) CHECK (in.midi (i, 0x8f, key, 64, id));
		for (unsigned j = 0; j < depth; ++j) {
			if (!i || (i + j) % 3 != 1) CHECK (in.point (gain_id + j, i, (1 + (i + j + seq) % 4) * .25));
		}
		if (!i || i % 2) CHECK (in.midi (i, 0xb0, 1, (i + seq) % 2 ? 127 : 0));
	}
}

// Whole-block scalar oracle. It never uses the SDK views or node chunk sizes.
void verify (Material const& src, Material const& dst, unsigned depth)
{
	auto& a = src.data;
	auto& b = dst.data;
	unsigned frames = src.audio.frames;
	CHECK (dst.audio.frames == frames && dst.audio.channels == src.audio.channels && b.valid (frames, true));
	CHECK (a.count == b.count && a.used == b.used);
	for (unsigned i = 0; i < a.count; ++i) {
		auto& x = a.notes[i];
		auto& y = b.notes[i];
		CHECK (x.id == y.id && x.kind == y.kind && x.offset == y.offset && x.channel == y.channel &&
		       x.value == y.value && y.key == x.key + depth * (depth + 1) / 2);
	}
	for (unsigned j = 0; j < a.used; ++j) {
		auto& x = a.params[j];
		auto& y = b.params[j];
		CHECK (x.id == y.id && x.count == y.count);
		for (unsigned i = 0; i < x.count; ++i) {
			CHECK (x.offsets[i] == y.offsets[i] && y.values[i] == x.values[i] * (x.id == cc_base + 1 ? 1. : .5));
		}
	}
	unsigned note = 0, indices[queues] {};
	int key = 0;
	float gain[limit] = {1, 1, 1, 1}, cc = 0;
	for (unsigned i = 0; i < frames; ++i) {
		while (note < a.count && a.notes[note].offset == i) {
			auto& m = a.notes[note++];
			key = m.kind == Kind::On ? m.key : 0;
		}
		for (unsigned j = 0; j < a.used; ++j) {
			auto& q = a.params[j];
			if (indices[j] < q.count && q.offsets[indices[j]] == i) {
				float value = q.values[indices[j]++];
				if (q.id == cc_base + 1) cc = value;
				else gain[q.id - gain_id] = value;
			}
		}
		for (unsigned c = 0; c < src.audio.channels; ++c) {
			float x = src.audio.audio[c][i];
			for (unsigned j = 0; j < depth; ++j) {
				unsigned pitch = key ? key + j * (j + 1) / 2 : 0;
				x = x * gain[j] + (pitch * (c + 1) + cc * (j + 1)) / 4096.f;
			}
			CHECK (!std::memcmp (&x, &dst.audio.audio[c][i], sizeof x));
		}
	}
}

void series (Layout layout, unsigned depth, unsigned channels)
{
	Graph graph (layout, depth);
	Material src {}, dst {};
	unsigned seq = 0, total = 0, note_count = 0, point_count = 0, calls = 0;
	uint64_t bulk = 0;
	for (unsigned n : lengths) {
		make_input (src, n, channels, depth, ++seq);
		CHECK (graph.render (seq, int64_t (total) - 256, src, dst));
		verify (src, dst, depth);
		total += n;
		note_count += src.data.count;
		for (unsigned j = 0; j < src.data.used; ++j) point_count += src.data.params[j].count;
		for (unsigned j = 0; j < depth; ++j) calls += (n + cuts[j] - 1) / cuts[j];
		bulk += channels + 1 + 2 * src.data.used;
	}
	auto hops = layout == Layout::Private ? depth - 1 : 0;
	auto check = [&] (Counts c, unsigned repeats) {
		CHECK (c.calls == repeats * bulk && c.audio_bytes == repeats * channels * total * sizeof (float));
		CHECK (c.event_bytes == repeats * (note_count * sizeof (Note) + point_count * (sizeof (double) + sizeof (uint16_t))));
	};
	check (graph.edges, 2);
	check (graph.between, hops);
	CHECK (graph.calls == calls && graph.wakeups == graph.processes * seq);
	std::printf ("%s,%u,%u,%u,%u,%u,%u,%u,%lu,%lu,%lu,%lu,%lu,%lu,%lu,%lu\n",
	             names[unsigned (layout)], depth, channels, graph.processes, seq, total, note_count, point_count,
	             graph.calls, graph.wakeups, graph.edges.calls, graph.edges.audio_bytes, graph.edges.event_bytes,
	             graph.between.calls, graph.between.audio_bytes, graph.between.event_bytes);
}

// One active note and CC persist across unequal host blocks. The note-off
// lies on a node boundary only in the second block.
void carry (Layout layout)
{
	Graph graph (layout, 4);
	Material src {}, dst {};
	src.audio.channels = 6;
	src.audio.frames = 33;
	Input in {&src.audio, &src.data};
	CHECK (in.midi (32, 0x90, 60, 127, 42) && in.midi (32, 0xb0, 1, 127));
	CHECK (graph.render (1, -33, src, dst));
	verify (src, dst, 4);
	src.audio.frames = 129;
	src.data.clear ();
	CHECK (in.midi (63, 0x80, 60, 0, 42));
	CHECK (graph.render (2, 0, src, dst));
	CHECK (dst.data.count == 1 && !dst.data.used);
	auto& off = dst.data.notes[0];
	CHECK (off.kind == Kind::Off && off.key == 70 && off.id == 42 && off.offset == 63);
	for (unsigned c = 0; c < 6; ++c) {
		for (unsigned i = 0; i < 129; ++i) {
			float expected = (10 + (i < 63 ? 250 * (c + 1) : 0)) / 4096.f;
			CHECK (dst.audio.audio[c][i] == expected);
		}
	}
}

void recovery (Layout layout)
{
	Graph graph (layout, 4);
	Material src {}, dst {};
	make_input (src, 129, 6, 4, 1);
	CHECK (graph.render (1, 0, src, dst));
	verify (src, dst, 4);
	std::array<unsigned char, sizeof dst> original;
	std::memcpy (original.data (), &dst, sizeof dst);
	make_input (src, 257, 6, 4, 2);
	CHECK (!graph.render (2, 129, src, dst, 2)); // die with held note in third processor
	CHECK (graph.dead == (layout == Layout::Group ? 0u : 2u));
	CHECK (!graph.render (3, 386, src, dst));
	CHECK (!std::memcmp (original.data (), &dst, sizeof dst));
	graph.recover ();
	CHECK (graph.epoch == 2 && !graph.render (2, 129, src, dst) && !graph.render (3, 386, src, dst));
	CHECK (!std::memcmp (original.data (), &dst, sizeof dst));
	// No CC, gain or note snapshot to hide stale state on the first new block.
	src = {};
	src.audio.channels = 6;
	src.audio.frames = 65;
	src.audio.audio[5][64] = .125f;
	CHECK (graph.render (4, 386, src, dst));
	verify (src, dst, 4);
	make_input (src, 1024, 6, 4, 4);
	CHECK (graph.render (5, 451, src, dst));
	verify (src, dst, 4);
	std::fprintf (stderr, "PASS %s disconnect, no partial output, stale ticket refused, clean recovery\n",
	              names[unsigned (layout)]);
}
void slice_bounds ()
{
	Material src {};
	Bank out {};
	make_input (src, 64, 6, 4, 1);
	Transport t {0, 48000, 120, 0, 4, 4, true, false};
	auto never = [] (ProcessData&, uint64_t, void*) noexcept { std::abort (); return false; };
	for (unsigned n : {0u, 2u, 1025u}) {
		CHECK (!Adapter::run_slice (t, src.audio, src.data, out, 63, n, 1, never, nullptr));
	}
	CHECK (!Adapter::run_slice (t, src.audio, src.data, out, UINT32_MAX, 1, 1, never, nullptr));
	// Reject events beyond this slice even though they fit in the host block.
	Adapter::Events ev (out, 17, t, true, 17);
	Event e {};
	e.type = Event::kNoteOnEvent;
	e.sampleOffset = 17;
	CHECK (ev.addEvent (e) != kResultOk && out.bad);
	out.clear ();
	Adapter::Changes changes (out, 17, true, 17);
	int32 index;
	auto* q = changes.addParameterData (gain_id, index);
	CHECK (q && q->addPoint (0, .5, index) == kResultOk && index == 0);
	CHECK (q->addPoint (0, .25, index) == kResultOk && index == 0);
	CHECK (q->getPointCount () == 1 && out.params[0].offsets[0] == 17);
	CHECK (q->addPoint (17, .5, index) != kResultOk && out.bad);
}
} // namespace

int main ()
{
	slice_bounds ();
	std::puts ("layout,nodes,channels,processes,blocks,frames,markers,points,dsp_calls,requests,edge_copies,edge_pcm,edge_events,inter_copies,inter_pcm,inter_events");
	for (Layout layout : {Layout::Private, Layout::Relay, Layout::Group}) {
		for (unsigned depth : {2u, 4u}) {
			for (unsigned channels : {1u, 2u, 6u}) series (layout, depth, channels);
		}
		carry (layout);
		recovery (layout);
	}
	int status;
	CHECK (waitpid (-1, &status, WNOHANG) == -1 && errno == ECHILD);
	std::fprintf (stderr, "PASS all samples, marker IDs, MIDI, controls, slice positions and copy budgets\n");
}
