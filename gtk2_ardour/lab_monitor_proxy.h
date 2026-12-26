/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

/* Private to lab_monitor.cc. Both the application and decoder-only tests
 * use the same local-only demuxer, presentation timestamps and scaler. */
#include <cstdio>
#include <sys/file.h>
#include <sys/statvfs.h>
#include <fcntl.h>
#include <unistd.h>

namespace {
namespace Proxy {

constexpr uint64_t limit = 8ULL << 30;
constexpr uint64_t max_frames = 2000000;
constexpr uint64_t max_packet = 4 << 20;
using Digest = std::array<uint8_t, 32>;

struct Hash {
	std::unique_ptr<GChecksum, decltype (&g_checksum_free)> sum {g_checksum_new (G_CHECKSUM_SHA256), g_checksum_free};

	void add (const void* data, size_t size)
	{
		g_checksum_update (sum.get (), static_cast<const guchar*> (data), size);
	}

	Digest digest () const
	{
		Digest result;
		gsize size = result.size ();
		g_checksum_get_digest (sum.get (), result.data (), &size);
		return result;
	}
};

Digest
checksum (const AVPacket& packet)
{
	Hash hash;
	hash.add (packet.data, packet.size);
	return hash.digest ();
}

void
check (bool ok)
{
	if (!ok) throw Error ("Ошибка чтения или записи прокси.");
}

void
checkpoint (const std::atomic<bool>& cancel)
{
	if (cancel) throw Error ("Создание прокси отменено.");
}

bool
unchanged (const std::string& path, const struct stat& old)
{
	struct stat now;
	if (stat (path.c_str (), &now) || now.st_dev != old.st_dev || now.st_ino != old.st_ino ||
	    now.st_size != old.st_size || now.st_mtime != old.st_mtime || now.st_ctime != old.st_ctime) return false;
#ifdef __APPLE__
	return now.st_mtimespec.tv_nsec == old.st_mtimespec.tv_nsec && now.st_ctimespec.tv_nsec == old.st_ctimespec.tv_nsec;
#else
	return now.st_mtim.tv_nsec == old.st_mtim.tv_nsec && now.st_ctim.tv_nsec == old.st_ctim.tv_nsec;
#endif
}

/* Local, native-endian, fixed-width cache. Independent JPEG packets followed
 * by an array of Entry, the footer and SHA-256(entries || footer). Each
 * payload is checked before decoding, including the first read after a hit. */
struct Entry {
	int64_t pts;
	uint64_t end;
	Digest hash;
};

struct Footer {
	uint64_t magic = 0x4441575052580001ULL;
	Digest source;
	int64_t stream, num, den, origin, duration;
	int64_t width, height, sar_num, sar_den;
	int64_t scaled_width, scaled_height;
	uint64_t count = 0;

	Footer () = default;
	Footer (const Movie& movie)
		: stream (movie.video->index)
		, num (movie.video->time_base.num)
		, den (movie.video->time_base.den)
		, origin (movie.origin)
		, duration (movie.duration)
		, width (movie.decoder.codec->width)
		, height (movie.decoder.codec->height)
	{
		check (width > 0 && height > 0 && width <= 8192 && height <= 8192 && num > 0 && den > 0);
		const double scale = std::min ({1., 960. / width, 540. / height});
		scaled_width = std::max (2, int (width * scale) & ~1);
		scaled_height = std::max (2, int (height * scale) & ~1);
	}
};

static_assert (sizeof (Entry) == 48 && sizeof (Footer) == 136, "Unexpected proxy layout");

Digest
index_hash (const std::vector<Entry>& entries, const Footer& footer, const std::atomic<bool>& cancel)
{
	Hash hash;
	for (size_t i = 0; i < entries.size (); i += 4096) {
		checkpoint (cancel);
		hash.add (&entries[i], std::min<size_t> (4096, entries.size () - i) * sizeof (Entry));
	}
	hash.add (&footer, sizeof footer);
	return hash.digest ();
}

using File = std::unique_ptr<FILE, int (*) (FILE*)>;

File
file (int fd, const char* mode)
{
	check (fd >= 0);
	File handle (fdopen (fd, mode), fclose);
	if (!handle) close (fd);
	check (bool (handle));
	return handle;
}

struct Encoder {
	AVCodecContext* codec = nullptr;
	AVPacket* packet = av_packet_alloc ();
	AVFrame* frame = av_frame_alloc ();
	SwsContext* scaler = nullptr;

	~Encoder ()
	{
		avcodec_free_context (&codec);
		av_packet_free (&packet);
		av_frame_free (&frame);
		sws_freeContext (scaler);
	}

	void open (const Footer& info)
	{
		const auto* implementation = avcodec_find_encoder (AV_CODEC_ID_MJPEG);
		if (!frame || !packet || !implementation || !(codec = avcodec_alloc_context3 (implementation))) {
			throw Error ("Недоступен кодировщик MJPEG.");
		}
		codec->thread_count = 1;
		codec->width = frame->width = info.scaled_width;
		codec->height = frame->height = info.scaled_height;
		codec->time_base = {int (info.num), int (info.den)};
		codec->pix_fmt = AV_PIX_FMT_YUV420P;
		frame->format = codec->pix_fmt;
		codec->color_range = frame->color_range = AVCOL_RANGE_JPEG;
		codec->flags |= AV_CODEC_FLAG_QSCALE;
		frame->quality = codec->global_quality = 4 * FF_QP2LAMBDA;
		check (avcodec_open2 (codec, implementation, nullptr) >= 0 && av_frame_get_buffer (frame, 32) >= 0);
	}

	void encode (const AVFrame& input)
	{
		scaler = sws_getCachedContext (scaler, input.width, input.height, AVPixelFormat (input.format),
		                               frame->width, frame->height, codec->pix_fmt, SWS_BILINEAR, nullptr, nullptr, nullptr);
		const int* matrix = sws_getCoefficients (SWS_CS_DEFAULT);
		check (scaler && sws_setColorspaceDetails (scaler, matrix, input.color_range == AVCOL_RANGE_JPEG,
		                                         matrix, 1, 0, 1 << 16, 1 << 16) >= 0);
		check (av_frame_make_writable (frame) >= 0 &&
		       sws_scale (scaler, input.data, input.linesize, 0, input.height, frame->data, frame->linesize) == frame->height);
		frame->pts = input.pts;
		av_packet_unref (packet);
		check (avcodec_send_frame (codec, frame) >= 0 && avcodec_receive_packet (codec, packet) == 0 &&
		       packet->pts == input.pts && packet->size > 0 && uint64_t (packet->size) <= max_packet);
	}
};

/* One writer per private cache. No eviction of files that other monitors
 * may have open. A crashed writer leaves only a non-published .part. */
struct Writer {
	int directory = -1;
	int temporary = -1;
	std::string part;
	File output {nullptr, fclose};

	/* Keep the inode open through publication and cleanup. Another tool
	 * may have moved the temporary file or put a new one in its place. */
	bool owns_part () const
	{
		struct stat opened, named;
		return temporary >= 0 && !fstat (temporary, &opened) &&
		       !fstatat (directory, part.c_str (), &named, AT_SYMLINK_NOFOLLOW) &&
		       named.st_dev == opened.st_dev && named.st_ino == opened.st_ino;
	}

	~Writer ()
	{
		output.reset ();
		if (owns_part ()) unlinkat (directory, part.c_str (), 0);
		if (temporary >= 0) close (temporary);
		if (directory >= 0) close (directory);
	}

	uint64_t begin (const std::string& dir, uint64_t budget, const std::atomic<bool>& cancel)
	{
		directory = ::open (dir.c_str (), O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
		if (directory < 0 || flock (directory, LOCK_EX | LOCK_NB)) throw Error ("Кэш прокси занят.");
		struct stat locked;
		check (!fstat (directory, &locked) && locked.st_uid == geteuid () && !(locked.st_mode & 0077));
		std::unique_ptr<GDir, decltype (&g_dir_close)> listing (g_dir_open (dir.c_str (), 0, nullptr), g_dir_close);
		check (bool (listing));
		while (auto* name = g_dir_read_name (listing.get ())) {
			checkpoint (cancel);
			struct stat st;
			check (!fstatat (directory, name, &st, AT_SYMLINK_NOFOLLOW));
			if (!S_ISREG (st.st_mode)) continue;
			budget -= std::min<uint64_t> (budget, st.st_size);
		}
		part = ".part-" + std::to_string (g_random_int ()) + "-" + std::to_string (g_random_int ());
		temporary = openat (directory, part.c_str (), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0600);
		check (temporary >= 0);
		output = file (fcntl (temporary, F_DUPFD_CLOEXEC, 0), "wb");
		return budget;
	}

	void check_space (uint64_t needed) const
	{
		/* Keep a margin for recordings on the same filesystem. This
		 * cannot reserve space against other concurrent writers. */
		struct statvfs space;
		constexpr uint64_t margin = 512ULL << 20;
		if (fstatvfs (directory, &space) || !space.f_frsize ||
		    space.f_bavail <= (margin + needed) / space.f_frsize) {
			throw Error ("Мало свободного места для прокси.");
		}
	}

	void write (const void* data, size_t size)
	{
		check (fwrite (data, 1, size, output.get ()) == size);
	}

	void flush ()
	{
		check (!fflush (output.get ()) && !fsync (fileno (output.get ())) && !fclose (output.release ()));
	}

	void publish (const std::string& dest, const std::atomic<bool>& cancel)
	{
		/* flock only coordinates our writers. Never replace a file
		 * installed by someone else while the encoder was running. */
		const auto name = dest.substr (dest.rfind ('/') + 1);
		check (owns_part ());
		checkpoint (cancel);
		if (linkat (directory, part.c_str (), directory, name.c_str (), 0)) {
			throw Error ("Не удалось опубликовать прокси без перезаписи.");
		}
		/* The destructor unlinks the temporary name before reopen(). */
	}
};

struct Cache {
	std::string source, path;
	struct stat original, stored {};
	Footer info;
	File input {nullptr, fclose};
	std::vector<Entry> entries;
	Decoder decoder;
	AVPacket* packet = av_packet_alloc ();
	AVFrame* frame = av_frame_alloc ();

	SwsContext* scaler = nullptr;
#ifdef DAWLAB_MONITOR_DECODER_ONLY
	inline static void (*after_packet) (size_t, std::atomic<bool>&) = nullptr;
#endif

	Cache (const std::string& video, const Movie& movie)
		: source (video), original (movie.input.stamp), info (movie)
	{
	}

	~Cache ()
	{
		sws_freeContext (scaler);
		av_packet_free (&packet);
		av_frame_free (&frame);
	}

	void check_source () const
	{
		if (!unchanged (source, original)) throw Error ("Исходник изменился. Откройте видео заново.");
	}

	void build (Writer& writer, uint64_t budget, std::atomic<bool>& cancel)
	{
		Movie movie;
		movie.open (source, cancel);
		check_source ();
		check (movie.video->index == info.stream && movie.origin == info.origin && movie.duration == info.duration &&
		       movie.video->time_base.num == info.num && movie.video->time_base.den == info.den);
		Encoder encoder;
		encoder.open (info);
		uint64_t bytes = 0, next_check = 0;
		while (movie.receive ()) {
			checkpoint (cancel);
			auto& current = *movie.next;
			const auto sar = av_guess_sample_aspect_ratio (movie.input.format, movie.video, &current);
			if (entries.empty ()) {
				info.sar_num = sar.num;
				info.sar_den = sar.den;
			}
			if (current.width != info.width || current.height != info.height ||
			    sar.num != info.sar_num || sar.den != info.sar_den ||
			    current.best_effort_timestamp == AV_NOPTS_VALUE ||
			    (!entries.empty () && entries.back ().pts >= current.pts) ||
			    current.decode_error_flags || (current.flags & AV_FRAME_FLAG_CORRUPT)) {
				throw Error ("Нестабильный формат кадра или порядок PTS.");
			}
			encoder.encode (current);
			checkpoint (cancel);
			const auto& jpeg = *encoder.packet;
			bytes += jpeg.size;
			if (entries.size () >= max_frames ||
			    bytes + (entries.size () + 1) * sizeof (Entry) + sizeof (Footer) + sizeof (Digest) > budget) {
				throw Error ("Достигнут лимит кэша прокси.");
			}
			if (bytes >= next_check) {
				constexpr uint64_t interval = 8 << 20;
				writer.check_space (interval + max_packet + entries.size () * sizeof (Entry));
				next_check = bytes + interval;
			}
			writer.write (jpeg.data, jpeg.size);
			entries.push_back ({current.pts, bytes, checksum (jpeg)});
#ifdef DAWLAB_MONITOR_DECODER_ONLY
			if (after_packet) after_packet (entries.size (), cancel);
#endif
			av_frame_unref (&current);
		}
		checkpoint (cancel);
		check (!entries.empty () && !movie.input.file->error &&
		       (movie.video->nb_frames <= 0 || uint64_t (movie.video->nb_frames) == entries.size ()));
		info.count = entries.size ();
		writer.check_space (entries.size () * sizeof (Entry) + sizeof (Footer) + sizeof (Digest));
		const auto hash = index_hash (entries, info, cancel);
		for (size_t i = 0; i < entries.size (); i += 4096) {
			checkpoint (cancel);
			writer.write (&entries[i], std::min<size_t> (4096, entries.size () - i) * sizeof (Entry));
		}
		writer.write (&info, sizeof info);
		writer.write (hash.data (), hash.size ());
		checkpoint (cancel);
		writer.flush ();
		check_source ();
		writer.publish (path, cancel);
	}

	void read (uint64_t offset, void* data, size_t size)
	{
		check (fseeko (input.get (), offset, SEEK_SET) == 0 && fread (data, 1, size, input.get ()) == size);
	}

	void reopen (std::atomic<bool>& cancel, uint64_t budget)
	{
		input = file (::open (path.c_str (), O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW), "rb");
		check (!fstat (fileno (input.get ()), &stored) && S_ISREG (stored.st_mode) &&
		       stored.st_size >= int64_t (sizeof (Footer) + sizeof (Digest)) && uint64_t (stored.st_size) <= budget);
		Footer saved;
		Digest hash;
		const uint64_t offset = stored.st_size - sizeof saved - sizeof hash;
		read (offset, &saved, sizeof saved);
		read (offset + sizeof saved, &hash, sizeof hash);
		if (saved.magic != info.magic || saved.source != info.source || saved.stream != info.stream ||
		    saved.num != info.num || saved.den != info.den || saved.origin != info.origin || saved.duration != info.duration ||
		    saved.width != info.width || saved.height != info.height ||
		    saved.scaled_width != info.scaled_width || saved.scaled_height != info.scaled_height ||
		    saved.sar_num < 0 || saved.sar_num > INT_MAX || saved.sar_den < 0 || saved.sar_den > INT_MAX ||
		    !saved.count || saved.count > max_frames || saved.count * sizeof (Entry) >= offset) {
			throw Error ("Прокси устарел или повреждён.");
		}
		const uint64_t payload = offset - saved.count * sizeof (Entry);
		entries.resize (saved.count);
		uint64_t end = 0;
		for (size_t i = 0; i < entries.size (); ++i) {
			if (i % 4096 == 0) {
				checkpoint (cancel);
				read (payload + i * sizeof (Entry), &entries[i], std::min<size_t> (4096, entries.size () - i) * sizeof (Entry));
			}
			const Entry& entry = entries[i];
			check (entry.end > end && entry.end - end <= max_packet && entry.pts != AV_NOPTS_VALUE &&
			       (!i || entry.pts > entries[i - 1].pts));
			end = entry.end;
		}
		check (end == payload && hash == index_hash (entries, saved, cancel));
		info = saved;
		check_source ();
		const auto* implementation = avcodec_find_decoder (AV_CODEC_ID_MJPEG);
		check (packet && frame && implementation && (decoder.codec = avcodec_alloc_context3 (implementation)));
		decoder.codec->thread_count = 1;
		decoder.codec->max_pixels = 1024 * 576;
		check (avcodec_open2 (decoder.codec, implementation, nullptr) >= 0);
	}

	void prepare (std::atomic<bool>& cancel, uint64_t budget)
	{
		check_source ();
		Hash hash;
		{
			auto stream = file (::open (source.c_str (), O_RDONLY | O_NONBLOCK | O_CLOEXEC), "rb");
			struct stat st;
			check (!fstat (fileno (stream.get ()), &st) && S_ISREG (st.st_mode) &&
			       st.st_dev == original.st_dev && st.st_ino == original.st_ino && st.st_size == original.st_size);
			std::array<char, 65536> block;
			for (off_t left = st.st_size; left > 0;) {
				checkpoint (cancel);
				const size_t size = std::min<off_t> (left, block.size ());
				check (fread (block.data (), 1, size, stream.get ()) == size);
				hash.add (block.data (), size);
				left -= size;
			}
		}
		check_source ();
		checkpoint (cancel);
		info.source = hash.digest ();
		const auto dir = std::string (g_get_user_cache_dir ()) + "/dawlab-video-v1";
		struct stat st;
		check (g_path_is_absolute (dir.c_str ()) && !g_mkdir_with_parents (dir.c_str (), 0700) &&
		       !lstat (dir.c_str (), &st) && S_ISDIR (st.st_mode) && st.st_uid == geteuid () && !(st.st_mode & 0077));
		path = dir + "/" + g_checksum_get_string (hash.sum.get ()) + ".proxy";
		if (lstat (path.c_str (), &st)) {
			check (errno == ENOENT);
			Writer writer;
			const auto remaining = writer.begin (dir, budget, cancel);
			if (lstat (path.c_str (), &st)) {
				check (errno == ENOENT);
				build (writer, remaining, cancel);
			}
		}
		reopen (cancel, budget);
	}

	bool locate (int64_t target)
	{
		check_source ();
		if (!unchanged (path, stored)) throw Error ("Кэш прокси изменился.");
		auto it = std::upper_bound (entries.begin (), entries.end (), target,
		                           [] (int64_t pts, const Entry& entry) { return pts < entry.pts; });
		if (it != entries.begin ()) --it;
		if (frame->data[0] && frame->pts == it->pts) return false;
		const auto start = it == entries.begin () ? 0 : (it - 1)->end;
		av_packet_unref (packet);
		check (av_new_packet (packet, it->end - start) >= 0);
		read (start, packet->data, packet->size);
		check (checksum (*packet) == it->hash);
		check (avcodec_send_packet (decoder.codec, packet) == 0 && avcodec_receive_frame (decoder.codec, frame) == 0 &&
		       (frame->format == AV_PIX_FMT_YUVJ420P || frame->format == AV_PIX_FMT_YUV420P) &&
		       frame->width == info.scaled_width && frame->height == info.scaled_height &&
		       !frame->decode_error_flags && !(frame->flags & AV_FRAME_FLAG_CORRUPT));
		frame->pts = it->pts;
		return true;
	}

	double ratio () const
	{
		double aspect = double (info.width) / info.height;
		if (info.sar_num && info.sar_den) aspect *= double (info.sar_num) / info.sar_den;
		return aspect;
	}
};

/* Playback owns the only consumer. Publication through done transfers
 * exclusive access to cache and error. The builder never touches the preview Movie,
 * GTK, the session, or the playback request queue. */
struct Job {
	Cache cache;
	ProxyToken cancel;
	std::atomic<bool> done {false};
	std::string error;
	std::thread worker;

	Job (const std::string& path, const Movie& movie, const ProxyToken& token, uint64_t budget = limit)
		: cache (path, movie)
		, cancel (token)
		, worker ([this, budget] {
			try {
				cache.prepare (*cancel, budget);
			} catch (const std::exception& e) {
				error = e.what ();
			}
			done = true;
		})
	{
	}

	~Job ()
	{
		if (!done) *cancel = true;
		worker.join ();
	}
};

} // namespace Proxy
} // namespace
