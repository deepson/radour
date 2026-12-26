// SPDX-License-Identifier: GPL-3.0-or-later
// Private Dummy acceptance client for the installed, unmodified libardour.
#include <array>
#include <chrono>
#include <csignal>
#include <cstring>
#include <fstream>
#include <iostream>
#include <iterator>
#include <stdexcept>
#include <sys/resource.h>
#include <thread>

#include "common.h"
#include "ardour/audioengine.h"
#include "ardour/export_handler.h"
#include "ardour/export_status.h"
#include "ardour/export_timespan.h"
#include "ardour/export_channel_configuration.h"
#include "ardour/export_format_specification.h"
#include "ardour/export_filename.h"
#include "ardour/route.h"
#include "wav_batch.h"

using namespace ARDOUR;

namespace {

struct Part {
	const char* route;
	const char* label;
	int channels;
};

constexpr Part parts[] = {
	{"Voice A", "01-voice-a", 1}, {"Voice B", "02-voice-b", 1},
	{"Music", "03-music", 2}, {"Master", "04-mix", 2}
};

struct Delivery {
	WavBatch plan;
	WavBatch::Files paths;
	std::string folder;

	Delivery ()
	{
		char path[] = "/delivery/.d10-XXXXXX";
		if (!mkdtemp (path)) {
			throw std::runtime_error ("cannot stage on destination filesystem");
		}
		folder = path;
	}

	~Delivery ()
	{
		// WavBatch removes stranded originals from this list on failed rollback.
		for (auto const& p : paths) {
			::unlink (p.first.c_str ());
		}
		::rmdir (folder.c_str ());
	}
};

void compare (std::string const& file, Part const& part, int64_t frames)
{
	std::ifstream expected (std::string ("/case/reference/") + part.label + ".f32", std::ios::binary);
	SF_INFO audio {};
	std::unique_ptr<SNDFILE, decltype (&sf_close)> input (sf_open (file.c_str (), SFM_READ, &audio), sf_close);
	if (!expected || !input || audio.channels != part.channels || audio.samplerate != 48000 || audio.frames != frames) {
		throw std::runtime_error (std::string ("wrong geometry ") + part.label + " channels=" +
		                          std::to_string (audio.channels) + " frames=" + std::to_string (audio.frames));
	}
	std::array<float, 2048> got, want;
	for (int64_t pos = 0; pos < frames;) {
		auto n = std::min<int64_t> (1024, frames - pos);
		size_t bytes = n * part.channels * sizeof (float);
		if (!expected.read (reinterpret_cast<char*> (want.data ()), bytes) ||
		    sf_readf_float (input.get (), got.data (), n) != n) {
			throw std::runtime_error ("short read: " + file);
		}
		if (std::memcmp (got.data (), want.data (), bytes)) {
			size_t i = 0;
			while (i < bytes && reinterpret_cast<char*> (got.data ())[i] == reinterpret_cast<char*> (want.data ())[i]) {
				++i;
			}
			auto sample = i / sizeof (float);
			throw std::runtime_error (std::string ("PCM mismatch ") + part.label + " frame=" +
			                          std::to_string (pos + sample / part.channels) + " channel=" +
			                          std::to_string (sample % part.channels) + " got=" + std::to_string (got[sample]) +
			                          " expected=" + std::to_string (want[sample]));
		}
		pos += n;
	}
	if (expected.peek () != EOF || sf_error (input.get ())) {
		throw std::runtime_error ("incomplete comparison: " + file);
	}
}

void render (Session& session, samplepos_t start, samplepos_t end, std::string const& trial)
{
	if (session.engine ().current_backend_name () != "Dummy" ||
	    !session.wait_for_auto_connect () || session.nominal_sample_rate () != 48000 ||
	    start < 0 || start >= end || end > session.current_end_sample ()) {
		throw std::runtime_error ("invalid range, rate or routing");
	}

	Delivery output;
	auto handler = session.get_export_handler ();
	auto span = handler->add_timespan ();
	span->set_range (start, end);
	span->set_range_id ("dialogue");
	span->set_name ("dialogue");
	auto fmt = handler->add_format ();
	fmt->set_name ("D10");
	fmt->set_type (ExportFormatBase::T_Sndfile);
	fmt->set_extension ("wav");
	fmt->set_format_id (ExportFormatBase::F_WAV);
	fmt->set_sample_format (ExportFormatBase::SF_Float);
	fmt->set_sample_rate (ExportFormatBase::SR_48);
	fmt->set_analyse (false);
	fmt->set_tag (false);

	for (auto const& part : parts) {
		auto route = session.route_by_name (part.route);
		if (!route || route->output ()->n_ports ().n_audio () != unsigned (part.channels)) {
			throw std::runtime_error (std::string ("wrong route: ") + part.route);
		}
		auto channels = handler->add_channel_config ();
		channels->set_name (part.label);
		// In the negative control the first mono voice is exported twice.
		int const extra = trial == "channels" && &part == &parts[0] ? 1 : 0;
		for (int c = 0; c < part.channels + extra; ++c) {
			ComparableSharedPtr<PortExportChannel> channel (new PortExportChannel);
			channel->add_port (route->output ()->audio (c % part.channels));
			channels->register_channel (channel);
		}
		auto filename = handler->add_filename ();
		filename->set_folder (output.folder);
		filename->include_timespan = false;
		filename->include_channel_config = true;
		filename->set_channel_config (channels);
		filename->set_timespan (span);
		std::string base = std::string (part.label) + ".wav";
		auto target = "/delivery/" + base;
		auto pending = output.folder + "/" + base;
		output.plan.expect (target, {"dialogue", start, end - start, 48000, part.channels});
		output.paths.emplace_back (pending, target);
		if (filename->get_path (fmt) != pending || !handler->add_export_config (span, channels, fmt, filename, {})) {
			throw std::runtime_error ("invalid stem plan");
		}
	}
	if (trial == "short") {
		// A mono WAV fits, a stereo WAV cannot fit. Only this process is limited.
		rlim_t bytes = (end - start) * 6;
		rlimit limit {bytes, bytes};
		if (signal (SIGXFSZ, SIG_IGN) == SIG_ERR || setrlimit (RLIMIT_FSIZE, &limit)) {
			throw std::runtime_error ("cannot arm short write");
		}
	}
	if (handler->do_export () != 0) {
		throw std::runtime_error ("export start failed");
	}
	auto status = session.get_export_status ();
	while (status->running ()) {
		std::this_thread::sleep_for (std::chrono::milliseconds (10));
	}
	status->finish (TRS_UI);
	if (status->aborted () || status->errors ()) {
		throw std::runtime_error ("export aborted");
	}
	handler.reset ();
	for (size_t i = 0; i < std::size (parts); ++i) {
		compare (output.paths[i].first, parts[i], end - start);
	}
	output.plan.publish (output.paths);
	std::cout << "D10 published 4" << std::endl;
}
} // namespace

int main (int argc, char** argv)
{
	if (argc != 4 || ::access ("/case/.d10-dummy", F_OK)) {
		return 2;
	}
	SessionUtils::init (true);
	auto session = SessionUtils::load_session ("/case/Parts", "Parts");
	int result = 1;
	try {
		render (*session, std::stoll (argv[1]), std::stoll (argv[2]), argv[3]);
		result = 0;
	} catch (std::exception const& e) {
		std::cerr << "D10 refused " << e.what () << std::endl;
	}
	SessionUtils::unload_session (session);
	SessionUtils::cleanup ();
	return result;
}
