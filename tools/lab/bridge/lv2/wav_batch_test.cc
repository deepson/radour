// SPDX-License-Identifier: GPL-3.0-or-later
// Unit probe only. No injected faults or test switches in libardour.
#include "wav_batch.h"
#include <iostream>

static unsigned calls;
static bool fail_install;
static bool fail_restore;

extern "C" int __real_renameat2 (int, const char*, int, const char*, unsigned);

extern "C" int
__wrap_renameat2 (int src, const char* from, int dst, const char* to, unsigned flags)
{
	++calls;
	if ((calls == 4 && fail_install) || (calls == 5 && fail_restore)) {
		errno = EIO;
		return -1;
	}
	return __real_renameat2 (src, from, dst, to, flags);
}

int main (int argc, char** argv)
{
	char dir[PATH_MAX];
	if (argc != 2 || !::getcwd (dir, sizeof dir) || ::access (".d9-synthetic", F_OK)) {
		return 2;
	}
	std::string mode (argv[1]);
	std::string root (dir);
	fail_install = mode == "rollback" || mode == "recovery";
	fail_restore = mode == "recovery";

	ARDOUR::WavBatch batch;
	ARDOUR::WavBatch::Files files;
	try {
		for (std::string const name : {"A_Raw.wav", "A_Peak.wav", "B_Raw.wav", "B_Peak.wav"}) {
			bool const a = name.front () == 'A';
			auto out = root + "/" + name;
			batch.expect (out, {a ? "A" : "B", a ? 0 : 16384, a ? 12289 : 79653, 48000, 2});
			files.emplace_back (root + "/stage/" + name, out);
		}
		if (mode == "incomplete") {
			files.pop_back ();
		} else if (mode == "changed") {
			if (::rename ("external.wav", "A_Raw.wav")) {
				return 3;
			}
		}
		batch.publish (files);
	} catch (std::runtime_error const& e) {
		std::cout << e.what () << " calls=" << calls << " cleanup=" << files.size () << std::endl;
		for (auto const& f : files) {
			if (fail_restore && f.first == root + "/stage/B_Raw.wav") {
				return 4; // cleanup must not delete the only copy of the old take
			}
		}
		return 1;
	}
	std::cout << "committed calls=" << calls << std::endl;
	return 0;
}
