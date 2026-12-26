// SPDX-License-Identifier: GPL-3.0-or-later
// Headless pixel oracle for the GUI fixture. No GTK, X server, audio or Cargo.
#define DAWLAB_MONITOR_DECODER_ONLY
#include "lab_monitor.cc"

#include <cairo.h>
#include <cstdlib>
#include <iostream>
#include <iterator>

// ASS is a project document, SubRip is demuxed by FFmpeg. No plain SRT importer.
extern "C" const DawCueResult* daw_cues_parse (DawCueBytes) { std::abort (); }
extern "C" void daw_cues_free (const DawCueResult*) { std::abort (); }

// Reproduce LabMonitor::Impl::draw on memory surfaces, with no display.
static void crop (const Request& req, Picture& picture)
{
	using Surface = std::unique_ptr<cairo_surface_t, decltype (&cairo_surface_destroy)>;
	Surface source (cairo_image_surface_create_for_data (reinterpret_cast<unsigned char*> (picture.pixels.data ()),
	                                                    CAIRO_FORMAT_RGB24, picture.width, picture.height, picture.pitch * 4),
	                cairo_surface_destroy);
	Surface target (cairo_image_surface_create (CAIRO_FORMAT_RGB24, req.width, req.height), cairo_surface_destroy);
	std::unique_ptr<cairo_t, decltype (&cairo_destroy)> cr (cairo_create (target.get ()), cairo_destroy);
	const double scale = std::min (double (req.width) / picture.width, double (req.height) / picture.height);
	cairo_translate (cr.get (), (req.width - scale * picture.width) / 2, (req.height - scale * picture.height) / 2);
	cairo_scale (cr.get (), scale, scale);
	cairo_set_source_surface (cr.get (), source.get (), 0, 0);
	cairo_paint (cr.get ());
	cairo_surface_flush (target.get ());
	if (cairo_status (cr.get ()) || cairo_surface_status (target.get ()) ||
	    cairo_image_surface_get_stride (target.get ()) != 720 * 4) throw Error ("Cairo failed");
	const auto* pixels = cairo_image_surface_get_data (target.get ());
	std::cout.write (reinterpret_cast<const char*> (pixels + 55 * 720 * 4), 340 * 720 * 4);
}

int main (int argc, char** argv)
{
	if (argc < 4) return 2;
	try {
		const std::string root = argv[1];
		if (root + "/cache" != g_get_user_cache_dir () || root != g_get_home_dir ()) return 2;
		std::ifstream script (root + "/monitor.ass", std::ios::binary);
		Request req;
		req.project = std::make_shared<const std::string> (std::istreambuf_iterator<char> (script), std::istreambuf_iterator<char> ());
		req.source = Project;
		req.video = root + "/monitor.mkv";
		req.offset = -1000;
		req.width = 720;
		req.height = 399;
		req.revision = 1;
		std::atomic<bool> stop {false};
		std::atomic<uint64_t> revision {1};
		Playback playback;
		std::shared_ptr<Picture> shown;
		auto render = [&] {
			auto out = playback.render (req, stop, revision);
			if (!out.message.empty ()) throw Error (out.message);
			if (out.picture) shown = out.picture;
			if (!shown || shown->width > 720 || shown->height < 395) throw Error ("Invalid dimensions");
		};
		for (int pass = 0; pass < 4; ++pass) {
			if (pass == 1) {
				req.proxy = std::make_shared<std::atomic<bool>> (false);
				render ();
				const auto deadline = std::chrono::steady_clock::now () + std::chrono::seconds (20);
				while (!playback.proxy->done) {
					if (std::chrono::steady_clock::now () >= deadline) throw Error ("Proxy timeout");
					std::this_thread::sleep_for (std::chrono::milliseconds (2));
				}
			} else if (pass == 2) {
				req.source = Embedded;
				req.stream_id = 1;
				req.offset = 0;
				req.revision = ++revision;
			} else if (pass == 3) {
				req.source = Project;
				req.stream_id = -1;
				req.offset = -1000;
				req.revision = ++revision;
				req.proxy.reset ();
			}
			for (int i = 2; i < argc; ++i) {
				req.position = (std::stoll (argv[i]) - 10) * 100000;
				render ();
				if (playback.using_proxy != (pass == 1 || pass == 2)) throw Error ("Wrong decoder");
				crop (req, *shown);
			}
		}
	} catch (const std::exception& e) {
		std::cerr << e.what () << '\n';
		return 1;
	}
	return 0;
}
