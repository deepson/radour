// SPDX-License-Identifier: GPL-3.0-or-later
// Calf 0.90.9, deesser_audio_module::params_changed / freq_gain.
// Use the vendor coefficient and plotting functions. No DSP instance or audio.
#pragma once
#include <calf/giface.h>
#include <calf/biquad.h>
#include <array>
#include <cstdlib>
#include <cstdio>

namespace calf_plugins {
class deesser_curve final : public frequency_response_line_graph {
	const std::vector<float>& params;
	const unsigned rate;
	using Settings = std::array<float, 5>;
	mutable Settings drawn {};
	mutable dsp::biquad_d2 highpass, peak;

	Settings settings () const {
		// The parameter vector omits audio ports 0..3.
		return {{params[11], params[12], params[13], params[14], params[15]}};
	}

	void refresh () const {
		const auto s = settings ();
		if (s == drawn) return;
		highpass.set_hp_rbj (s[0] * (1 - 0.17), .707f, rate, s[2]);
		peak.set_peakeq_rbj (s[1], s[4], s[3], rate);
		drawn = s;
	}

public:
	explicit deesser_curve (const std::vector<float>& values)
		: params (values), rate (std::getenv ("DAWLAB_CALF_RATE") ?
		      std::strtoul (std::getenv ("DAWLAB_CALF_RATE"), nullptr, 10) : 0) {}

	float freq_gain (int, double hz) const override {
		return highpass.freq_gain (hz, rate) * peak.freq_gain (hz, rate);
	}

	bool get_layers (int, int generation, unsigned& layers) const override {
		// Calf can query twice before the expose event. Only acknowledge
		// the new settings when the curve has actually been painted.
		if (!rate || (generation && settings () == drawn)) return false;
		layers = LG_CACHE_GRID | LG_CACHE_GRAPH;
		return true;
	}

	bool get_graph (int i, int line, int phase, float* data, int n, cairo_iface* ctx, int* mode) const override {
		if (!rate || line || phase || n < 2) return false;
		refresh ();
		bool ok = frequency_response_line_graph::get_graph (i, line, phase, data, n, ctx, mode);
		if (ok && std::getenv ("DAWLAB_CALF_TRACE"))
			std::fprintf (stderr, "CALF11 graph %u split %.9g gain4500 %.9g\n", rate, drawn[0], freq_gain (i, 4500));
		return ok;
	}
};
} // namespace calf_plugins
