/*
 * Copyright (C) 2005-2006 Taybin Rutkin <taybin@taybin.com>
 * Copyright (C) 2005-2009 Sampo Savolainen <v2@iki.fi>
 * Copyright (C) 2005-2018 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2005 Karsten Wiese <fzuuzf@googlemail.com>
 * Copyright (C) 2006-2015 David Robillard <d@drobilla.net>
 * Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2007-2017 Tim Mayberry <mojofunk@gmail.com>
 * Copyright (C) 2013-2016 Colin Fletcher <colin.m.fletcher@googlemail.com>
 * Copyright (C) 2013-2017 John Emmas <john@creativepost.co.uk>
 * Copyright (C) 2013-2017 Nick Mainsbridge <mainsbridge@gmail.com>
 * Copyright (C) 2013-2019 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2014-2019 Ben Loftis <ben@harrisonconsoles.com>
 * Copyright (C) 2015 André Nusser <andre.nusser@googlemail.com>
 * Copyright (C) 2006-2014 David Robillard <d@drobilla.net>
 * Copyright (C) 2006-2017 Paul Davis <paul@linuxaudiosystems.com>
 * Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
 * Copyright (C) 2012-2019 Robin Gareus <robin@gareus.org>
 * Copyright (C) 2015-2018 Ben Loftis <ben@harrisonconsoles.com>
 * Copyright (C) 2016-2017 Nick Mainsbridge <mainsbridge@gmail.com>
 * Copyright (C) 2016 Tim Mayberry <mojofunk@gmail.com>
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
// SPDX-License-Identifier: GPL-3.0-or-later
// REG-02. Based on Editor::normalize_region and AudioRegion::normalize.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_ops.cc#L5524-L5670
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/audioregion.cc#L1931-L1953
// Measurements and application run on the stopped owner, outside process().
// Validate all inputs and gains before changing any region. History retains
// the measured constraints so redo never rereads audio or analyses a plugin.
struct NormalTarget {
    float peak, rms, loudness;
    bool each, true_peak, use_rms, use_loudness;
};

struct NormalReading {
    double sample = 0, rms = 0, tp = 0;
    float loudness = -200;
    void include (NormalReading const& x) {
        sample = std::max (sample,x.sample);
        tp = std::max (tp,std::max (sample,x.tp));
        rms = std::max (rms,x.rms);
        loudness = std::max (loudness,x.loudness);
    }
};

struct NormalBudget : PBD::Progress {
    std::chrono::steady_clock::time_point deadline = std::chrono::steady_clock::now () + 270s;
    void set_overall_progress (float) override {
        if (std::chrono::steady_clock::now () >= deadline) cancel ();
    }
    void check () { require (!cancelled (), "analysis_timeout"); }
};

void normalize_clips (std::vector<AudioClip> const& regions, NormalTarget const& cfg, uint64_t& revision) {
    NormalBudget progress;
    std::vector<NormalReading> readings;
    NormalReading group;
    for (auto const& region : regions) {
        NormalReading m;
        m.sample = region->maximum_amplitude (&progress);
        progress.check ();
        require (std::isfinite (m.sample) && m.sample>=0, "analysis_failed");
        if (m.sample>=GAIN_COEFF_SMALL) {
            if (cfg.use_rms) {
                m.rms = region->rms (&progress);
                progress.check ();
                require (std::isfinite (m.rms) && m.rms>0, "analysis_failed");
            }
            if (cfg.use_loudness || cfg.true_peak) {
                float peak, integrated, short_term, momentary;
                bool ok = region->loudness (peak,integrated,short_term,momentary,&progress);
                progress.check ();
                require (ok && (!cfg.true_peak || (std::isfinite (peak) && peak>0)), "analysis_failed");
                m.tp = peak;
                if (cfg.use_loudness) {
                    m.loudness = integrated != -200 ? integrated : short_term != -200 ? short_term : momentary;
                    require (std::isfinite (m.loudness), "analysis_failed");
                }
            }
        }
        group.include (m);
        readings.push_back (m);
    }
    struct Planned {
        AudioClip region;
        float old, amplitude, target;
    };
    std::vector<Planned> plan;
    for (size_t j=0; j<regions.size (); ++j) {
        auto const& m = cfg.each ? readings[j] : group;
        double amplitude = cfg.true_peak ? m.tp : m.sample;
        float target = cfg.peak;
        auto constrain = [&] (double measurement, float limit) {
            if (measurement / dB_to_coefficient (limit) > amplitude / dB_to_coefficient (target)) {
                target = limit;
                amplitude = measurement;
            }
        };
        if (cfg.use_rms) constrain (m.rms,cfg.rms);
        if (cfg.use_loudness && m.loudness > -200)
            constrain (dB_to_coefficient (m.loudness),cfg.loudness);
        float amp = amplitude;
        if (amp < GAIN_COEFF_SMALL) continue;
        float linear = dB_to_coefficient (target);
        if (linear == 1.f) linear -= std::numeric_limits<float>::epsilon ();
        float old = regions[j]->scale_amplitude ();
        if (linear == amp || old == linear / amp) continue;
        require (std::isfinite (amp) && linear / amp <= 16.f, "normalization_gain");
        plan.push_back ({regions[j],old,amp,target});
    }
    if (!plan.empty ()) edit ({[this,plan=std::move (plan)] (double forward) {
        for (auto const& p : plan) {
            if (forward) p.region->normalize (p.amplitude,p.target);
            else p.region->set_scale_amplitude (p.old);
        }
        session.set_dirty ();
    },0,1},revision);
}
