// SPDX-License-Identifier: GPL-3.0-or-later
// Included by wire.h in the Calf UI namespace. Pinned to Deesser.ttl.
constexpr char plugin[] = "http://calf.sourceforge.net/plugins/Deesser";
constexpr char external[] = "urn:dawlab:calf-deesser:external-v1";
constexpr char model[] = "Deesser";
constexpr char slug[] = "deesser";
constexpr char prefix[] = "CALF11";
constexpr unsigned threshold = 11;
constexpr Port inputs[] = {
	{"Bypass", 0, 1, 0, true}, {}, {}, {}, {},
	{"Detection", 0, 1, 0, true}, {"Mode", 0, 1, 0, true},
	{"Threshold", 0.000976563f, 1, .125f}, {"Ratio", 1, 20, 3},
	{"Laxity", 1, 100, 15, true}, {"Makeup", 1, 64, 1},
	{"Split (Hz)", 10, 18000, 6000}, {"Peak (Hz)", 10, 18000, 4500},
	{"Gain", .0625f, 16, 1}, {"Level", .0625f, 16, 4},
	{"Peak Q", .1f, 100, 1}, {"S/C-Listen", 0, 1, 0, true}
};
