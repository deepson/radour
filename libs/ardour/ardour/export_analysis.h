/*
 * Copyright (C) 2016 Robin Gareus <robin@gareus.org>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */

#pragma once

#include <algorithm>
#include <cstring>
#include <map>
#include <memory>
#include <set>
#include <utility>
#include <vector>


#include "ardour/types.h"

namespace ARDOUR
{
struct ExportAnalysis {
public:
	ExportAnalysis (size_t w = 800, size_t b = 200)
		: width (w)
		, peak (0)
		, truepeak (0)
		, loudness_range (0)
		, integrated_loudness (0)
		, max_loudness_short (0)
		, max_loudness_momentary (0)
		, loudness_hist {}
		, loudness_hist_max (0)
		, have_loudness (false)
		, have_lufs_graph (false)
		, have_dbtp (false)
		, norm_gain_factor (1.0)
		, normalized (false)
		, n_channels (1)
		, n_samples (0)
		, freq {}
	{
		b     = std::max<size_t> (100, b);
		width = std::max<size_t> (800, width);

		peaks.resize (2);
		peaks[0].resize (width);
		peaks[1].resize (width);
		spectrum.resize (width);

		for (size_t i = 0; i < width; ++i) {
			spectrum[i].resize (b);
		}

		init_graphs (nullptr);
	}

	ExportAnalysis (const ExportAnalysis& other)
		: width (other.width)
		, peak (other.peak)
		, truepeak (other.truepeak)
		, loudness_range (other.loudness_range)
		, integrated_loudness (other.integrated_loudness)
		, max_loudness_short (other.max_loudness_short)
		, max_loudness_momentary (other.max_loudness_momentary)
		, loudness_hist_max (other.loudness_hist_max)
		, have_loudness (other.have_loudness)
		, have_lufs_graph (other.have_lufs_graph)
		, have_dbtp (other.have_dbtp)
		, norm_gain_factor (other.norm_gain_factor)
		, normalized (other.normalized)
		, n_channels (other.n_channels)
		, n_samples (other.n_samples)
		, peaks (other.peaks)
		, spectrum (other.spectrum)
		, truepeakpos {other.truepeakpos[0], other.truepeakpos[1]}
	{
		// The histogram and frequency labels are independent of graph width.
		std::memcpy (loudness_hist, other.loudness_hist, sizeof (loudness_hist));
		std::memcpy (freq, other.freq, sizeof (freq));
		init_graphs (&other);
	}

	ExportAnalysis& operator= (ExportAnalysis const& other)
	{
		if (this == &other) {
			return *this;
		}
		ExportAnalysis copy (other);
		using std::swap;
		swap (width, copy.width);
		swap (peak, copy.peak);
		swap (truepeak, copy.truepeak);
		swap (loudness_range, copy.loudness_range);
		swap (integrated_loudness, copy.integrated_loudness);
		swap (max_loudness_short, copy.max_loudness_short);
		swap (max_loudness_momentary, copy.max_loudness_momentary);
		swap (loudness_hist, copy.loudness_hist);
		swap (loudness_hist_max, copy.loudness_hist_max);
		swap (have_loudness, copy.have_loudness);
		swap (have_lufs_graph, copy.have_lufs_graph);
		swap (have_dbtp, copy.have_dbtp);
		swap (norm_gain_factor, copy.norm_gain_factor);
		swap (normalized, copy.normalized);
		swap (n_channels, copy.n_channels);
		swap (n_samples, copy.n_samples);
		swap (freq, copy.freq);
		swap (peaks, copy.peaks);
		swap (spectrum, copy.spectrum);
		swap (lgraph_i, copy.lgraph_i);
		swap (lgraph_s, copy.lgraph_s);
		swap (lgraph_m, copy.lgraph_m);
		swap (limiter_pk, copy.limiter_pk);
		swap (truepeakpos, copy.truepeakpos);
		return *this;
	}

	~ExportAnalysis ()
	{
		delete[] lgraph_i;
		delete[] lgraph_s;
		delete[] lgraph_m;
		delete[] limiter_pk;
	}

	size_t width;
	float  peak;
	float  truepeak;
	float  loudness_range;
	float  integrated_loudness;
	float  max_loudness_short;
	float  max_loudness_momentary;
	int    loudness_hist[540];
	int    loudness_hist_max;
	bool   have_loudness;
	bool   have_lufs_graph;
	bool   have_dbtp;
	float  norm_gain_factor;
	bool   normalized;

	uint32_t n_channels;
	uint32_t n_samples;
	uint32_t freq[6]; // y-pos, 50, 100, 500, 1k, 5k, 10k [Hz]

	std::vector<std::vector<PeakData> > peaks;
	std::vector<std::vector<float> >    spectrum;

	float* lgraph_i;
	float* lgraph_s;
	float* lgraph_m;
	float* limiter_pk;

	std::set<samplecnt_t> truepeakpos[2]; // bins with >= -1dBTB

private:
	void init_graphs (ExportAnalysis const* source)
	{
		// Preserve the public pointer layout. Hold all four allocations until
		// construction can finish, including when a later allocation fails.
		std::unique_ptr<float[]> i (new float[width]);
		std::unique_ptr<float[]> s (new float[width]);
		std::unique_ptr<float[]> m (new float[width]);
		std::unique_ptr<float[]> pk (new float[width]);
		if (source) {
			std::copy_n (source->lgraph_i, width, i.get ());
			std::copy_n (source->lgraph_s, width, s.get ());
			std::copy_n (source->lgraph_m, width, m.get ());
			std::copy_n (source->limiter_pk, width, pk.get ());
		} else {
			// Same unavailable loudness sentinel as ebu_r128_proc.cc.
			std::fill_n (i.get (), width, -200.f);
			std::fill_n (s.get (), width, -200.f);
			std::fill_n (m.get (), width, -200.f);
			std::fill_n (pk.get (), width, 0.f);
		}
		lgraph_i   = i.release ();
		lgraph_s   = s.release ();
		lgraph_m   = m.release ();
		limiter_pk = pk.release ();
	}
};

typedef std::shared_ptr<ExportAnalysis>        ExportAnalysisPtr;
typedef std::map<std::string, ExportAnalysisPtr> AnalysisResults;

} // namespace ARDOUR
