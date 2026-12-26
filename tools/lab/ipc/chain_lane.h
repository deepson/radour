// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include "chain_page.h"
#include "ardour/ladspa.h"

#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <optional>

namespace LabChains {
using LabIPC::alignment;
using LabIPC::Block;
using LabIPC::max_frames;
using LabIPC::Worker;

// Both baselines and workers use the same trusted fixture, with no plugin scan.
struct Module {
	void* module = nullptr;
	LADSPA_Descriptor const* descriptor = nullptr;

	Module ()
	{
		std::error_code error;
		auto exe = std::filesystem::read_symlink ("/proc/self/exe", error);
		if (error || !exe.is_absolute ()) {
			return;
		}
		module = dlopen ((exe.parent_path () / "chain_effect.so").c_str (), RTLD_NOW | RTLD_LOCAL);
		if (!module) {
			return;
		}
		auto entry = reinterpret_cast<LADSPA_Descriptor_Function> (dlsym (module, "ladspa_descriptor"));
		auto d = entry ? entry (0) : nullptr;
		if (!d || d->UniqueID != 0xfad407 || !d->Label || std::strcmp (d->Label, "lab_ipc_affine") ||
		    d->PortCount != 7 || !d->instantiate || !d->activate || !d->connect_port || !d->run ||
		    !d->deactivate || !d->cleanup || LADSPA_IS_INPLACE_BROKEN (d->Properties)) {
			return;
		}
		descriptor = d;
	}

	Module (Module const&) = delete;
	Module& operator= (Module const&) = delete;
	~Module () { if (module) dlclose (module); }
};

struct Stage {
	LADSPA_Handle handle {};
	float gain = 1.f, bias = 0.f, fault = 0.f;
};

struct Lane {
	Page* page;
	unsigned index;
	LADSPA_Descriptor const* plugin;
	Stage stage[limit];
	std::optional<Worker> receiver;
	// Port storage stays valid even before the first block and during cleanup.
	alignas (alignment) float silent[2][max_frames] {};

	void audio (LADSPA_Handle h, float* l, float* r) noexcept
	{
		plugin->connect_port (h, 0, l);
		plugin->connect_port (h, 1, r);
		plugin->connect_port (h, 2, l);
		plugin->connect_port (h, 3, r);
	}

	bool open (Page& p, unsigned lane, LADSPA_Descriptor const* d)
	{
		page = &p;
		index = lane;
		plugin = d;
		receiver.emplace (p.rings[lane]);
		for (unsigned i = 0; i < p.stages; ++i) {
			auto& s = stage[i];
			s.handle = d->instantiate (d, 48000);
			if (!s.handle) {
				return false;
			}
			audio (s.handle, silent[0], silent[1]);
			d->connect_port (s.handle, 4, &s.gain);
			d->connect_port (s.handle, 5, &s.bias);
			d->connect_port (s.handle, 6, &s.fault);
			d->activate (s.handle);
		}
		return true;
	}

	~Lane ()
	{
		for (auto& s : stage) {
			if (s.handle) {
				audio (s.handle, silent[0], silent[1]);
				plugin->deactivate (s.handle);
				plugin->cleanup (s.handle);
				page->cleaned.fetch_add (1);
			}
		}
	}

	// Each block carries a fresh gain and bias for each stage at offset 0.
	// This fixture has no DSP memory that needs rebuilding after a restart.
	bool run (Block& b) noexcept
	{
		if (b.channels != 2) {
			return false;
		}
		auto const fault = page->fault.load (std::memory_order_relaxed);
		for (unsigned i = 0; i < page->stages; ++i) {
			unsigned const id = page->first_stage + i;
			auto& s = stage[i];
			s.fault = (fault >> 8) == address (index, id) ? float (fault & 255) : 0.f;
			bool gain = false, bias = false;
			unsigned first = 0;
			auto segment = [&] (unsigned end) {
				if (end > first) {
					audio (s.handle, b.audio[0] + first, b.audio[1] + first);
					plugin->run (s.handle, end - first);
					first = end;
				}
			};
			for (unsigned j = 0; j < b.count; ++j) {
				auto const& e = b.events[j];
				if (e.size || e.id / 2 != id) {
					continue; // preserve MIDI and controls for other stages
				}
				if (e.offset && !(gain && bias)) {
					return false;
				}
				segment (e.offset);
				if (e.id & 1) {
					s.bias = e.value;
					bias = true;
				} else {
					s.gain = e.value;
					gain = true;
				}
			}
			if (!(gain && bias)) {
				return false;
			}
			segment (b.frames);
			audio (s.handle, silent[0], silent[1]);
		}
		return true;
	}
};

} // namespace LabChains
