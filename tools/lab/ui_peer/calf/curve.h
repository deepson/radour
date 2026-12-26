// SPDX-License-Identifier: GPL-3.0-or-later
// Adapter for the Calf 0.90.9 line-graph widget. The child has no DSP pointer.
// Only the static transfer curve is observable from scalar LV2 controls.
// Never substitute peak meters for the compressor's private detector state.
#pragma once
#include <calf/giface.h>
#include <calf/primitives.h>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>

namespace calf_plugins {
class compressor_curve final : public line_graph_iface {
	// Calf parameters start after the four LV2 audio ports.
	const std::vector<float>& params;
	using Settings = std::array<float, 5>;
	mutable Settings drawn {};
	Settings settings () const {
		return {{params[6], params[7], params[11], params[10], params[0]}};
	}

	// Same log-domain endpoints and tangents as Calf's update_curve and
	// output_level (Thor Harald Johansen et al., src/modules_comp.cpp).
	struct Scale {
		float threshold, lower, upper, slope, right, makeup;
		explicit Scale (const Settings& s) {
			threshold = std::log (s[0]);
			const float half = std::log (s[2]) * .5f;
			lower = threshold - half;
			upper = threshold + half;
			slope = IS_FAKE_INFINITY (s[1]) ? 0.f : 1.f / s[1];
			right = threshold + half * slope;
			makeup = s[3];
		}
		float output (float input) const {
			float x = std::log (input);
			if (x <= lower) return input * makeup;
			float y = x >= upper ? threshold + (x - threshold) * slope :
			          dsp::hermite_interpolation (x, lower, upper, lower, right, 1.f, slope);
			return std::exp (y) * makeup;
		}
	};

public:
	explicit compressor_curve (const std::vector<float>& values) : params (values) {}

	bool get_layers (int, int generation, unsigned& layers) const override {
		if (generation && settings () == drawn) return false;
		layers = LG_CACHE_GRID | LG_CACHE_GRAPH;
		return true;
	}

	bool get_graph (int, int line, int, float* data, int points, cairo_iface* ctx, int*) const override {
		if (line > 1 || points < 2) return false;
		const Settings s = settings ();
		Scale scale (s);
		for (int i = 0; i < points; ++i) {
			float x = 2.f * i / (points - 1) - 1.f;
			data[i] = line ? dB_grid (scale.output (dB_grid_inv (x))) : x;
		}
		bool active = line ? s[4] < .5f : s[4] >= .5f;
		ctx->set_source_rgba (.15f, .2f, 0, active ? .8f : .3f);
		if (!line) ctx->set_line_width (1);
		else {
			drawn = s;
			if (std::getenv ("DAWLAB_CALF_TRACE"))
				std::fprintf (stderr, "CALF10 curve %.9g at_unity %.9g\n", s[0], scale.output (1.f));
		}
		return true;
	}

	bool get_gridline (int, int idx, int, float& pos, bool& vertical,
	                   std::string& legend, cairo_iface* ctx) const override {
		if (!get_freq_gridline (idx / 2, pos, vertical, legend, ctx, false)) return false;
		vertical = idx % 2;
		if (vertical) {
			pos = (pos + 1.f) * .5f;
			auto space = legend.find (' ');
			if (space != std::string::npos) legend.erase (space);
			if (idx & 4) legend.clear ();
		}
		return true;
	}
};
} // namespace calf_plugins
