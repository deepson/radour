// SPDX-License-Identifier: GPL-3.0-or-later
#define DAWLAB_MONITOR_DECODER_ONLY
#include "lab_monitor.cc"

#include <filesystem>
#include <iostream>

namespace {
namespace fs = std::filesystem;
using namespace std::chrono_literals;

void require (bool condition, const std::string& context)
{
	if (!condition) throw Error (context);
}

struct Preview {
	std::atomic<bool> stop {false};
	std::atomic<uint64_t> revision {1};
	Playback playback;
	Request request;
	std::shared_ptr<Picture> shown;

	explicit Preview (const std::string& path)
	{
		request.video = path;
		request.width = 640;
		request.height = 360;
		request.revision = 1;
	}

	Result render (int64_t us, bool failed = false)
	{
		request.position = us;
		auto result = playback.render (request, stop, revision);
		require (result.revision == request.revision, "Stale result");
		require (failed != result.message.empty (), request.video + " unexpected result " + result.message);
		if (result.picture) shown = result.picture;
		require (bool (shown), "No picture");
		return result;
	}

	void enable (bool failure = false)
	{
		request.proxy = std::make_shared<std::atomic<bool>> (false);
		render (request.position);
		for (int i = 0; i < 5000 && playback.proxy && !playback.proxy->done; ++i) {
			std::this_thread::sleep_for (1ms);
		}
		auto result = render (request.position, failure);
		require (playback.using_proxy != failure && bool (result.picture), "Proxy did not switch on pause");
	}

	void text (int source, int offset)
	{
		request.source = source;
		request.offset = offset;
		request.revision = ++revision;
		const int64_t start = (100 + offset) * 1000;
		const int64_t end = (750 + offset) * 1000;
		for (auto us : {start - 1, start, end - 1, end, start + 1}) {
			render (us);
			require (playback.using_proxy && (shown->pixels != playback.base->pixels) == (us >= start && us < end),
			         "Wrong subtitle boundary " + std::to_string (us));
		}
	}
};

int frame_id (const Picture& picture)
{
	int id = 0;
	for (int bit = 0; bit < 8; ++bit) {
		const int green = (picture.pixels.at ((2 * bit + 1) * picture.width / 16) >> 8) & 255;
		require (green < 64 || green > 192, "Ambiguous ID");
		if (green > 192) id |= 1 << bit;
	}
	return id;
}

void timeline (const std::string& path, bool vfr)
{
	std::string cached;
	fs::file_time_type modified;
	for (int pass = 0; pass < 2; ++pass) {
		Preview p (path);
		p.render (0);
		require (!p.playback.proxy, "Proxy enabled implicitly");
		auto at = [vfr] (int i) { return 100 * (vfr && i > 40 ? 40 + (i - 40) * 2 : i); };
		// Prime the original decoder's four-frame history. The builder
		// and every subsequent proxy seek must leave it untouched.
		for (int i = 64; i <= 68; ++i) {
			p.render (at (i) * 1000);
			require (frame_id (*p.shown) == i, "Wrong original frame");
		}
		const auto seeks = p.playback.movie->seek_count;
		p.enable ();
		const auto& cache = p.playback.proxy->cache;
		if (!pass) {
			cached = cache.path;
			modified = fs::last_write_time (cached);
		} else {
			require (cached == cache.path && fs::last_write_time (cached) == modified, "Rebuilt existing cache");
		}
		require (cache.info.count == 90 && cache.info.origin == 5000 &&
		         cache.info.num == 1 && cache.info.den == 1000, "Incorrect source clock");
		auto visit = [&] (int i, int64_t us) {
			p.render (us);
			require (cache.entries.at (i).pts == 5000 + at (i) && cache.frame->pts == 5000 + at (i) &&
			         frame_id (*p.shown) == i, "Wrong PTS or ID " + path + " at " + std::to_string (us));
		};
		for (int i = 0; i < 90; ++i) {
			visit (i, at (i) * 1000);
			visit (i, at (i + 1) * 1000 - 1);
		}
		for (int i = 89; i >= 0; --i) visit (i, at (i) * 1000);
		visit (89, 40000000);
		visit (0, -1);
		require (!p.render (0).picture, "Paused redraw");
		p.request.width = 320;
		require (p.render (0).picture && p.shown->height == 180, "Resize on pause");
		p.request.proxy.reset ();
		require (p.render (at (68) * 1000).picture && !p.playback.proxy && frame_id (*p.shown) == 68, "Disable proxy");
		for (int i = 67; i >= 64; --i) {
			p.render (at (i) * 1000);
			require (frame_id (*p.shown) == i && p.playback.movie->seek_count == seeks,
			         "Proxy disturbed the original decoder's recent frames");
		}
	}
	std::cout << path << " PTS, pixel IDs, reverse, pause, EOF, cache hit OK\n";
}

void fractional (const std::string& path)
{
	Preview p (path);
	p.enable ();
	const auto& cache = p.playback.proxy->cache;
	require (cache.info.num == 1 && cache.info.den == 24000 && cache.info.origin == 0, "MP4 time base");
	for (int i = 1; i < 90; ++i) {
		const int64_t first_us = (int64_t (i) * 1001 * 1000000 + 23999) / 24000;
		p.render (first_us - 1);
		require (cache.frame->pts == (i - 1) * 1001 && frame_id (*p.shown) == i - 1, "Early fractional frame");
		p.render (first_us);
		require (cache.frame->pts == i * 1001 && frame_id (*p.shown) == i, "Late fractional frame");
	}
	std::cout << "24000/1001 sub-millisecond boundaries OK\n";
}

void subtitles (const std::string& root)
{
	Preview p (root + "tracks.mkv");
	p.enable ();
	p.text (Embedded, 0);
	p.text (Embedded + 1, 0);
	require (p.playback.movie->subtitles.size () == 2, "Original streams missing");
	Preview shifted (root + "shifted.mkv");
	shifted.enable ();
	require (shifted.playback.proxy->cache.info.origin == 5000, "Shifted MKV origin");
	shifted.text (Embedded, 0);
	shifted.text (Embedded + 1, 0);
	p.request.video = root + "held.mkv";
	p.request.source = External;
	p.request.external = root + "text.ass";
	p.request.revision = ++p.revision;
	p.enable ();
	const auto& cache = p.playback.proxy->cache;
	require (cache.info.origin > 0, "Expected non-zero start");
	p.text (External, 1800);
	p.request.project = std::make_shared<const std::string> ("1\n00:00:00,100 --> 00:00:00,750\nTest\n");
	p.text (Project, -100);
	p.text (Project, 1800);
	p.render (3099999);
	require (cache.frame->pts == cache.info.origin, "VFR hold");
	p.render (3100000);
	require (cache.frame->pts == cache.info.origin + 3100, "VFR boundary");

	Preview scaled (root + "scaled.mp4");
	scaled.render (0);
	const auto size = scaled.shown->height;
	scaled.enable ();
	require (scaled.shown->height == size && scaled.playback.proxy->cache.frame->width == 960, "SAR or scale");
	std::cout << "ASS/SRT, offset, VFR hold, source change, downscale and SAR OK\n";
}

void flip (const std::string& path, size_t offset)
{
	std::fstream file (path, std::ios::in | std::ios::out | std::ios::binary);
	char byte;
	require (bool (file.seekg (offset).get (byte)), "Failed to read fixture");
	require (bool (file.seekp (offset).put (byte ^ 1)), "Failed to modify fixture");
}

uint64_t used (const fs::path& dir)
{
	uint64_t bytes = 0;
	for (const auto& entry : fs::directory_iterator (dir)) {
		require (entry.path ().extension () == ".proxy", "Leaked partial file");
		bytes += entry.file_size ();
	}
	return bytes;
}

void publication (const std::string& root)
{
	const std::string dir = root + "cache/dawlab-video-v1";
	const auto before = used (dir);
	const auto dest = dir + "/occupied.proxy";
	const auto source = root + "fixed.mp4";
	std::atomic<bool> cancel {false};
	// A non-cooperating process creates a file after the initial lstat.
	// The install must fail without replacing that directory entry.
	for (bool replace_part : {false, true}) {
		std::string foreign;
		{
			Proxy::Writer writer;
			writer.begin (dir, Proxy::limit, cancel);
			writer.write ("test", 4);
			foreign = replace_part ? dir + "/" + writer.part : dest;
			if (replace_part) fs::remove (foreign);
			fs::create_hard_link (source, foreign);
			writer.flush ();
			bool refused = false;
			try {
				writer.publish (dest, cancel);
			} catch (const Error&) {
				refused = true;
			}
			require (refused, "Published over a foreign file or installed a substituted temporary file");
		}
		require (fs::exists (foreign) && fs::equivalent (foreign, source), "Removed a foreign file");
		fs::remove (foreign);
		require (!fs::exists (dest) && used (dir) == before, "Publication left unexpected files");
	}
	std::cout << "No overwrite on concurrent creation or temporary file substitution OK\n";
}

void limits (const std::string& root)
{
	const std::string dir = root + "cache/dawlab-video-v1";
	const std::string source = root + "fixed.mp4";
	const auto before = used (dir);
	Preview p (source);
	p.render (0);
	auto& original = *p.playback.movie;
	// Stop the real job deterministically with an unpublished file open.
	// An unconditional join without first signalling cancel would time out.
	static std::atomic<bool> encoding {false};
	Proxy::Cache::after_packet = [] (size_t count, std::atomic<bool>& flag) {
		if (count != 10) return;
		encoding = true;
		while (!flag) std::this_thread::sleep_for (1ms);
	};
	for (int action = 0; action < 3; ++action) {
		encoding = false;
		{
			Preview active (source);
			active.request.proxy = std::make_shared<std::atomic<bool>> (false);
			active.render (0);
			while (!encoding && !active.playback.proxy->done) std::this_thread::sleep_for (1ms);
			require (encoding && !active.playback.using_proxy && active.render (300000).picture, "Original stalled while encoding");
			require (!fs::exists (active.playback.proxy->cache.path), "Premature publication");
			if (action == 0) {
				*active.request.proxy = true;
				active.request.proxy.reset ();
				active.render (500000);
				require (!active.playback.proxy, "Disable did not cancel");
			} else if (action == 1) {
				active.request.video = root + "tracks.mkv";
				active.request.revision = ++active.revision;
				active.enable ();
			}
			// Action 2 destroys Playback while the encoder is blocked.
		}
		require (used (dir) == before, "Cancellation published or leaked a file");
	}
	Proxy::Cache::after_packet = nullptr;
	{
		Proxy::Job tiny (source, original, std::make_shared<std::atomic<bool>> (false), before + 1200);
		while (!tiny.done) std::this_thread::sleep_for (1ms);
		require (tiny.error.find ("лимит") != std::string::npos && used (dir) == before, "Aggregate quota failed");
	}
	{
		Proxy::Writer other;
		std::atomic<bool> cancel {false};
		other.begin (dir, Proxy::limit, cancel);
		p.enable (true);
		require (p.playback.proxy_error.find ("занят") != std::string::npos, "Writer lock");
		p.request.proxy.reset ();
		p.render (300000);
	}
	require (used (dir) == before, "Unpublished temporary file remained");
	p.enable ();
	require (used (dir) > before, "Retry after cancellation");
	std::cout << "In-flight cancellation, atomic cleanup, aggregate quota, lock, retry OK\n";
}

void failures (const std::string& root)
{
	const auto path = root + "cfr.mkv";
	std::string cached;
	{
		Preview p (path);
		p.enable ();
		cached = p.playback.proxy->cache.path;
		fs::resize_file (cached, fs::file_size (cached) - 1);
		require (p.render (6700000, true).picture && !p.playback.using_proxy && frame_id (*p.shown) == 67,
		         "No same-request fallback on live cache change");
		require (!p.playback.proxy, "Kept bad proxy");
	}
	{
		Preview p (path);
		p.enable (true);
		require (frame_id (*p.shown) == 0, "Accepted truncated cache");
	}
	fs::remove (cached);
	{
		Preview p (path);
		p.enable ();
	}
	flip (cached, 10);
	{
		Preview p (path);
		p.enable (true);
		require (frame_id (*p.shown) == 0, "Accepted damaged JPEG");
	}
	flip (cached, 10);
	flip (cached, fs::file_size (cached) - sizeof (Proxy::Footer) - sizeof (Proxy::Digest) - 1);
	{
		Preview p (path);
		p.enable (true);
		require (frame_id (*p.shown) == 0, "Accepted damaged index");
	}
	fs::remove (cached);

	// Change one byte of an uncompressed source without changing
	// length, timestamps in the stream or file mtime.
	const std::string raw = root + "raw.avi";
	std::string first, second;
	{
		Preview p (raw);
		p.enable ();
		Preview off (raw);
		off.render (0);
		first = p.playback.proxy->cache.path;
		const auto mtime = fs::last_write_time (raw);
		fs::copy_file (raw, raw + ".new");
		flip (raw + ".new", 10000);
		fs::last_write_time (raw + ".new", mtime);
		fs::rename (raw + ".new", raw);
		require (p.render (400000, true).picture && !p.playback.using_proxy, "Stale live source");
		off.request.revision = ++off.revision;
		off.render (400000);
		require (!Proxy::unchanged (raw, off.playback.movie->input.stamp), "Unsolicited reopen");
		off.request.revision = ++off.revision;
		++off.request.video_selection;
		off.render (400000);
		require (Proxy::unchanged (raw, off.playback.movie->input.stamp), "Same-path reselect kept old source with proxy off");
		p.request.revision = ++p.revision;
		++p.request.video_selection;
		p.enable ();
		second = p.playback.proxy->cache.path;
		require (first != second, "Cache identity ignored a byte change");
	}
	fs::copy_file (first, second, fs::copy_options::overwrite_existing);
	{
		Preview p (raw);
		p.enable (true);
		require (p.playback.proxy_error.find ("устарел") != std::string::npos, "Accepted foreign source digest");
	}
	std::cout << "Live fallback, truncation, corrupt JPEG/index and stale source rejection OK\n";
}

} // namespace

int main (int argc, char** argv)
{
	if (argc != 2) return 2;
	try {
		const auto root = std::string (argv[1]) + "/";
		require (root + "cache" == g_get_user_cache_dir (), "Run via proxy_test.py in an isolated cache");
		timeline (root + "cfr.mkv", false);
		timeline (root + "vfr.mkv", true);
		fractional (root + "fractional.mp4");
		subtitles (root);
		publication (root);
		limits (root);
		failures (root);
	} catch (const std::exception& e) {
		std::cerr << "Proxy test failed: " << e.what () << '\n';
		return 1;
	}
}
