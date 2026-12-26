// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

// Linux only. One owner of the destination directory for the duration of
// the job. No cross-file atomic visibility or power-loss recovery implied.
#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <map>
#include <set>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

#include <fcntl.h>
#include <limits.h>
#include <linux/fs.h>
#include <sndfile.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>

namespace ARDOUR {

class WavBatch {
public:
	using Files = std::vector<std::pair<std::string, std::string>>;
	struct Output {
		std::string range;
		int64_t     start;
		int64_t     frames;
		int         rate;
		int         channels;
		struct stat original {};
	};

	void expect (std::string const& path, Output output)
	{
		auto const sep = path.rfind ('/');
		char parent[PATH_MAX];
		if (path.empty () || path.front () != '/' || sep == 0 ||
		    !realpath (path.substr (0, sep).c_str (), parent) || path.substr (0, sep) != parent ||
		    output.frames <= 0 || output.channels < 1 || output.channels > 256 || output.rate <= 0) {
			throw std::runtime_error ("Invalid WAV batch destination or geometry");
		}
		if (::lstat (path.c_str (), &output.original) == 0) {
			if (!S_ISREG (output.original.st_mode) || output.original.st_nlink != 1 ||
			    !(output.original.st_mode & 0222) || ::access (path.c_str (), W_OK)) {
				throw std::runtime_error ("Not a writable single-link WAV destination: " + path);
			}
		} else if (errno != ENOENT) {
			throw std::runtime_error ("Cannot inspect WAV destination: " + path);
		} else {
			output.original = {};
		}
		if (!outputs.emplace (path, output).second) {
			throw std::runtime_error ("Duplicate WAV destination: " + path);
		}
	}

	std::map<std::string, Output> const& planned () const { return outputs; }

	// The graph owns all private names. On success they now hold the old
	// files. On failure it may remove only the uncommitted new material.
	void publish (Files& files) const
	{
		if (files.empty () || files.size () != outputs.size ()) {
			throw std::runtime_error ("Incomplete WAV batch");
		}
		std::set<std::string> seen;
		std::vector<Output const*> plan;
		for (auto const& f : files) {
			auto it = outputs.find (f.second);
			if (it == outputs.end () || !seen.insert (f.second).second ||
			    !complete (f.first, it->second) || !unchanged (f.second, it->second)) {
				throw std::runtime_error ("Missing, incomplete or changed WAV: " + f.second);
			}
			plan.push_back (&it->second);
		}

		// No allocations or callbacks between the first rename and rollback.
		for (size_t i = 0; i < files.size (); ++i) {
			auto& f = files[i];
			if (!unchanged (f.second, *plan[i]) || !move (f, *plan[i], false)) {
				bool restored = true;
				while (i > 0) {
					--i;
					if (!move (files[i], *plan[i], true)) {
						restored = false;
						// Never let graph cleanup delete the stranded original.
						std::fprintf (stderr, "WAV rollback failed: staged=%s target=%s\n",
						              files[i].first.c_str (), files[i].second.c_str ());
						files.erase (files.begin () + i);
					}
				}
				throw std::runtime_error (restored ? "WAV batch installation refused, rolled back"
				                                   : "WAV batch rollback incomplete, manual recovery required");
			}
		}
	}

private:
	static bool unchanged (std::string const& path, Output const& out)
	{
		struct stat now;
		auto const& old = out.original;
		if (::lstat (path.c_str (), &now)) {
			return old.st_mode == 0 && errno == ENOENT;
		}
		return old.st_mode && old.st_dev == now.st_dev && old.st_ino == now.st_ino &&
		       old.st_size == now.st_size && old.st_ctim.tv_sec == now.st_ctim.tv_sec &&
		       old.st_ctim.tv_nsec == now.st_ctim.tv_nsec;
	}

	static bool complete (std::string const& path, Output const& out)
	{
		struct stat info;
		if (::lstat (path.c_str (), &info) || !S_ISREG (info.st_mode) || info.st_nlink != 1) {
			return false;
		}
		SF_INFO audio {};
		SNDFILE* file = sf_open (path.c_str (), SFM_READ, &audio);
		if (!file) {
			return false;
		}
		float tail[256];
		bool const ok = audio.samplerate == out.rate && audio.channels == out.channels &&
		                (audio.format & SF_FORMAT_TYPEMASK) == SF_FORMAT_WAV &&
		                (audio.format & SF_FORMAT_SUBMASK) == SF_FORMAT_FLOAT &&
		                audio.frames == out.frames && sf_seek (file, out.frames - 1, SEEK_SET) == out.frames - 1 &&
		                sf_readf_float (file, tail, 1) == 1 && sf_error (file) == SF_ERR_NO_ERROR;
		return sf_close (file) == 0 && ok;
	}

	static bool move (Files::value_type const& f, Output const& out, bool undo)
	{
		auto from = f.first.c_str ();
		auto to   = f.second.c_str ();
		if (undo) {
			std::swap (from, to);
		}
		return ::renameat2 (AT_FDCWD, from, AT_FDCWD, to,
		                    out.original.st_mode ? RENAME_EXCHANGE : RENAME_NOREPLACE) == 0;
	}

	std::map<std::string, Output> outputs;
};

} // namespace ARDOUR
