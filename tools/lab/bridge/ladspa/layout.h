// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

namespace Voice {

constexpr unsigned long uid = 0xfad046; // Private fixture, not a registered LADSPA ID.
constexpr char label[] = "dawlab_peak_compressor";
constexpr char uri[] = "urn:dawlab:isolated-peak-compressor";
constexpr char property[] = "urn:dawlab:isolated-peak-compressor#peak-v1";

enum Port { Input, Output, Threshold, Ratio, Release, Seed, Peak, Ports };
constexpr unsigned controls = 3;
constexpr float low[] = {.015625f, 1, 1};
constexpr float high[] = {1, 20, 2000};
constexpr float defaults[] = {.25f, 2, 100};
constexpr float limit = 16;

// Reuse the D6 pipe transport. Reserve the final float of each vector
// for metadata. A negative marker also fails closed in a gain-only host.
constexpr float marker = -60401.f;
constexpr unsigned payload = 255;
constexpr float keep = -1.f;

} // namespace Voice
