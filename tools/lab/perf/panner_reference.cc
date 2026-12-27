// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-03. Record the input planes, the pre-existing output mix and the actual
// output of each Waf plugin. No pan law or smoothing code lives in this probe.
#include <algorithm>
#include <array>
#include <cstdint>
#include <dlfcn.h>
#include <fstream>
#include <iostream>
#include <memory>
#include <stdexcept>
#include <vector>

#include "common.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_port.h"
#include "ardour/audioengine.h"
#include "ardour/automation_control.h"
#include "ardour/buffer_set.h"
#include "ardour/io.h"
#include "ardour/pannable.h"
#include "ardour/panner.h"
#include "ardour/session.h"
#include "evoral/Curve.h"
#include "pbd/xml++.h"

namespace {
using namespace ARDOUR;
using namespace Temporal;
using Plane = std::vector<float>;
constexpr uint32_t capacity = 4097;
enum Action : uint8_t { Load, Target, Continue, Curve, Bypass, Direct };

void check (bool ok, const char* message)
{
	if (!ok) {
		throw std::runtime_error (message);
	}
}

struct Writer {
	std::ofstream out;
	uint32_t      blocks = 0;
	uint64_t      samples = 0;

	Writer ()
	{
		out.exceptions (std::ios::badbit | std::ios::failbit);
		out.open ("reference.bin", std::ios::binary);
		out.write ("RADPAN02", 8);
	}

	template<class T> void scalar (T x)
	{
		out.write (reinterpret_cast<char const*> (&x), sizeof (x));
	}

	void plane (float const* p, uint32_t n)
	{
		out.write (reinterpret_cast<char const*> (p), sizeof (float) * n);
	}
};

void copy_to_ports (Session& session, BufferSet& in, BufferSet& out, uint32_t n)
{
	auto* engine = AudioEngine::instance ();
	check (n <= engine->samples_per_cycle (), "bypass block exceeds Dummy period");
	std::shared_ptr<IO> io;
	PBD::Mutex::Lock lock (engine->process_lock ());
	// unregister_port can keep a port alive until the next process cycle.
	static unsigned serial = 0;
	io = std::make_shared<IO> (session, "Direct" + std::to_string (++serial), IO::Output);
	check (!io->ensure_io (out.count (), false), "Dummy port setup failed");
	// This is the branch used in Delivery::run when PannerShell is bypassed.
	io->copy_to_outputs (in, DataType::AUDIO, n, 0);
	for (unsigned ch = 0; ch < out.count ().n_audio (); ++ch) {
		out.get_audio (ch).read_from (io->audio (ch)->get_audio_buffer (n), n);
	}
}

// No panner selected, including an explicit 1-in/1-out direct path.
void direct (Writer& file, Session& session)
{
	constexpr uint32_t n = 37;
	for (uint8_t sources : {1, 2, 8, 16}) {
		for (uint8_t outputs : {1, 2, 8, 16}) {
			file.scalar (n);
			file.scalar (sources);
			file.scalar (uint8_t (Direct));
			file.scalar (outputs);
			BufferSet in, out;
			for (auto* b : {&in, &out}) {
				ChanCount channels (DataType::AUDIO, b == &in ? sources : outputs);
				b->ensure_buffers (channels, n);
				b->set_count (channels);
			}
			for (unsigned i = 0; i < sources; ++i) {
				auto plane = in.get_audio (i).data ();
				for (uint32_t j = 0; j < n; ++j) {
					plane[j] = (float (i * n + j) - 247.f) / 512.f;
				}
				plane[0] = -0.f; // polarity-inverted digital silence
				plane[n - 1] = 0.f;
				file.plane (plane, n);
			}
			copy_to_ports (session, in, out, n);
			for (unsigned i = 0; i < outputs; ++i) {
				file.plane (out.get_audio (i).data (), n);
			}
			file.samples += outputs * n;
			++file.blocks;
		}
	}
}

struct Probe {
	Writer&                    file;
	Session&                   session;
	uint8_t                    mode;
	PanPluginDescriptor*       plugin;
	std::shared_ptr<Pannable>  controls;
	std::shared_ptr<Panner>    pan;
	BufferSet                  in, out;
	uint32_t                   rng = 53731;

	Probe (Writer& w, Session& s, uint8_t m)
	    : file (w), session (s), mode (m)
	{
		auto path = "/engine/panners/libpan" + std::to_string (mode) + ".so";
		void* module = dlopen (path.c_str (), RTLD_NOW | RTLD_LOCAL);
		if (!module) {
			throw std::runtime_error (dlerror ());
		}
		auto get = reinterpret_cast<PanPluginDescriptor* (*)()> (dlsym (module, "panner_descriptor"));
		check (get, "missing panner_descriptor");
		plugin = get ();
		check (plugin && plugin->in == (mode == 0 ? 1 : 2) && plugin->out == 2, "wrong module");
		char const* uris[] = {"http://ardour.org/plugin/panner_1in2out",
		                      "http://ardour.org/plugin/panner_2in2out",
		                      "http://ardour.org/plugin/panner_balance"};
		check (plugin->panner_uri == uris[mode], "wrong panner URI");
		std::cout << plugin->panner_uri << std::endl;
		for (auto* b : {&in, &out}) {
			ChanCount channels (DataType::AUDIO, b == &in ? plugin->in : 2);
			b->ensure_buffers (channels, capacity);
			b->set_count (channels);
		}
	}

	void load (double p, double width)
	{
		pan.reset ();
		controls = std::make_shared<Pannable> (session, TimeDomainProvider (AudioTime));
		controls->pan_azimuth_control->set_value (p, PBD::Controllable::NoGroup);
		controls->pan_width_control->set_value (width, PBD::Controllable::NoGroup);
		// Position .5 and width zero coincide with the initial controls.
		// With no state the stereo factory would replace zero by full width.
		std::unique_ptr<XMLNode> state (&controls->get_state ());
		check (!controls->set_state (*state, PBD::Stateful::current_state_version) && controls->has_state (),
		       "could not restore pannable state");
		check (controls->pan_width_control->get_value () == double (float (width)), "initial width mismatch");
		pan.reset (plugin->factory (controls, nullptr));
		controls->set_panner (pan);
		check (pan->position () == double (float (p)), "initial position mismatch");
	}

	void target (double p, double width)
	{
		// Freeze and thaw like the stereo editor, using valid final pairs.
		pan->freeze ();
		pan->set_width (0.);
		pan->set_position (p);
		pan->set_width (width);
		pan->thaw ();
		check (pan->position () == p && (mode != 1 || pan->width () == width), "target rejected");
	}

	void automate (uint32_t n)
	{
		const samplepos_t start = 173;
		const samplepos_t end = start + n;
		Plane data[2] = {Plane (n), Plane (n)};
		pan_t* scratch[] = {data[0].data (), data[1].data ()};
		for (int k = 0; k < (mode == 1 ? 2 : 1); ++k) {
			auto list = (k == 0 ? controls->pan_azimuth_control : controls->pan_width_control)->list ();
			list->clear ();
			list->add (timepos_t (start), k == 0 ? 0. : -1., false, false);
			list->add (timepos_t (start + n/3), k == 0 ? .831 : .25, false, false);
			list->add (timepos_t (end), 1., false, false);
			// Give Rust the very same Evoral positions. The plugin will
			// independently evaluate the curves again before distributing.
			check (list->curve ().rt_safe_get_vector (timepos_t (start), timepos_t (end), scratch[k], n),
			       "automation unavailable");
			file.plane (scratch[k], n);
		}
		pan->distribute_automated (in, out, start, end, n, scratch);
	}

	float sample ()
	{
		rng = rng * 1664525u + 1013904223u;
		return float (int32_t (rng >> 8) - 8388608) / 8388608.f;
	}

	void block (Action action, uint32_t n, double p, double width, float gain, bool add, bool silent = false)
	{
		if (action == Load) {
			load (p, width);
		} else if (action == Target) {
			target (p, width);
		}
		file.scalar (n);
		file.scalar (mode);
		file.scalar (uint8_t (action));
		file.scalar (uint8_t (add));
		file.scalar (p);
		file.scalar (width);
		file.scalar (gain);

		for (auto* b : {&in, &out}) {
			for (unsigned ch = 0; ch < b->count ().n_audio (); ++ch) {
				float* plane = b->get_audio (ch).data ();
				for (uint32_t j = 0; j < n; ++j) {
					plane[j] = b == &in ? (silent ? 0.f : sample ()) : (add ? sample () : 0.f);
				}
				if (action == Load && b == &in && n >= 2) {
					// Recover each matrix column directly from isolated impulses.
					plane[0] = ch == 0 ? 1.f : 0.f;
					plane[1] = ch == 1 ? 1.f : 0.f;
				}
				file.plane (plane, n);
			}
		}

		if (action == Curve) {
			automate (n);
		} else if (action == Bypass) {
			copy_to_ports (session, in, out, n);
		} else {
			pan->distribute (in, out, gain, n);
		}
		for (int ch = 0; ch < 2; ++ch) {
			file.plane (out.get_audio (ch).data (), n);
		}
		++file.blocks;
		file.samples += 2 * n;
	}

	void run ()
	{
		for (auto p : {0., .00001, .125, .23, .3333333333, .49, .5, .76, .9, .99999, 1.}) {
			for (auto w : {1., -.9999, .2, -.25, 0., -1.}) {
				block (Load, 257, p, w, 1.f, false);
				block (Continue, 67, p, w, .637f, true);
				block (Continue, 31, p, w, 0.f, true);
				block (Continue, 1, p, w, -1.25f, false);
				block (Continue, 34, p, w, .75f, true, true);
				if (mode != 1) {
					break;
				}
			}
		}

		// Non-binary decimal values from the strip XML comparison.
		block (Load, 1024, .6031, .5937, 1.f, false);
		block (Load, 971, .4375, -.625, 1.f, false);
		block (Load, 230, .3125, 1., 1.f, false);

		// In-between controls and nontrivial accumulation. The expected
		// planes come from the same native calls as the named cases above.
		for (unsigned j = 0; j < 256; ++j) {
			double const p = .5 + .5 * sample ();
			double const w = sample ();
			block (Load, 257, p, w, 1.f, false);
			block (Continue, 127, p, w, sample (), true);
		}
		block (Load, 128, .5, 1., 1.f, false);
		block (Bypass, 16, .5, 1., 1.f, false);
		for (uint32_t n : {1, 2, 3, 7, 15, 16, 17, 31, 32, 63, 64, 65, 127, 128, 511, 4097}) {
			block (Target, n, .125, .25, .6f, true);
			block (Continue, n, .125, .25, 1.f, false);
			block (Target, n, .6875, -.5, 1.f, false);
			block (Continue, n, .6875, -.5, .85f, true);
			block (Target, n, .688, -.499, 0.f, false);
			block (Continue, n, .688, -.499, .5f, false);
		}
		// Interrupt preceding transitions, including sub-threshold
		// changes on one side while the other side is still moving.
		for (unsigned j = 0; j < 256; ++j) {
			double const p = .25 + .25 * (1. + sample ());
			double const w = .5 * sample ();
			block (Target, 1 + (j*23 % 197), p, w, sample (), j % 3 == 0);
		}
		for (uint32_t n : {7, 16, 17, 31, 64, 127, 128, 511, 4097}) {
			block (Curve, n, 0., 0., 1.f, false);
			block (Curve, n, 0., 0., 1.f, true);
			block (Continue, n, .688, -.499, 1.f, false);
		}
	}
};
}

int main ()
{
	try {
		check (std::ifstream ("/probe").good () && !std::ifstream ("/dev/snd").good (), "use the private runner");
		struct Runtime {
			Runtime () { SessionUtils::init (); }
			~Runtime () { SessionUtils::cleanup (); }
		} runtime;
		std::unique_ptr<Session, decltype (&SessionUtils::unload_session)> s (
		        SessionUtils::create_session ("/job/Test", "Test", 48000.f), SessionUtils::unload_session);
		check (s != nullptr, "no Dummy session");
		Writer file;
		for (uint8_t mode = 0; mode < 3; ++mode) {
			Probe (file, *s, mode).run ();
		}
		direct (file, *s);
		file.scalar (uint32_t (0));
		file.out.close ();
		std::cout << "Waf " << file.blocks << " blocks, " << file.samples << " output samples\n";
		return 0;
	} catch (std::exception const& error) {
		std::cerr << "panner: " << error.what () << std::endl;
		return 1;
	}
}
