/* SPDX-License-Identifier: GPL-3.0-or-later */

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <chrono>
#include <cstring>
#include <condition_variable>
#include <fstream>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <thread>
#include <vector>

extern "C" {
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/avutil.h>
#include <libswscale/swscale.h>
}

#include <glibmm/ustring.h>
#include "dub_cues.h"

#ifndef DAWLAB_MONITOR_DECODER_ONLY
#include <glibmm/main.h>
#include <ydk/gdkkeysyms.h>
#include <ytkmm/checkbutton.h>
#include <ytkmm/comboboxtext.h>
#include <ytkmm/drawingarea.h>
#include <ytkmm/filechooserbutton.h>
#include <ytkmm/label.h>
#include <ytkmm/spinbutton.h>

#include "ardour/session.h"
#include "lab_monitor.h"
#include "pbd/xml++.h"
#endif

#include <ass/ass.h>

#if defined(__linux__) || defined(__APPLE__)
#define DAWLAB_LOCAL_PROXY
#include <sys/stat.h>
#endif

namespace {

using Error = std::runtime_error;
constexpr size_t document_limit = 32 * 1024 * 1024;
constexpr AVRational micros {1, 1000000};
constexpr AVRational millis {1, 1000};

enum CaptionSource { NoCaptions, Project, External, Embedded };

/* A new token for each opt-in or video selection. GTK can cancel the
 * builder immediately even while the preview worker is busy seeking. */
using ProxyToken = std::shared_ptr<std::atomic<bool>>;

struct Request {
	ProxyToken proxy;
	std::string video;
	std::string external;
	std::shared_ptr<const std::string> project;
	int64_t position = 0; // microseconds relative to movie start
	int64_t offset = 0;   // milliseconds
	int width = 0;
	int height = 0;
	int source = NoCaptions;
	int stream_id = -1; // optional explicit container ID, independent of subtitle row
	uint64_t video_selection = 0; // explicit choice, independent of captions or proxy
	uint64_t revision = 0;
};

struct Picture {
	int width, height, pitch;
	std::vector<uint32_t> pixels;
};

struct Result {
	uint64_t revision = 0;
	std::vector<std::string> tracks;
	std::vector<int> stream_ids;
	std::shared_ptr<Picture> picture;
	std::string message;
	std::string proxy_note;
};

#ifdef DAWLAB_LOCAL_PROXY
using FileStamp = struct stat;
#else
struct FileStamp {};
#endif

FileStamp
require_local (const std::string& path)
{
	FileStamp stamp {};
#ifdef DAWLAB_LOCAL_PROXY
	if (!g_path_is_absolute (path.c_str ()) || stat (path.c_str (), &stamp) || !S_ISREG (stamp.st_mode)) {
#else
	if (!g_path_is_absolute (path.c_str ()) || !g_file_test (path.c_str (), G_FILE_TEST_IS_REGULAR)) {
#endif
		throw Error ("Выберите локальный файл.");
	}
	return stamp;
}

/* Hand the demuxer one already-open file. Reject playlists, image sequences,
 * script demuxers, sidecars and nested references, including local ones. */
struct Input {
	FileStamp stamp {};
	AVFormatContext* format = nullptr;
	AVIOContext* file = nullptr;
	AVPacket* packet = av_packet_alloc ();
	std::atomic<bool>* stopped = nullptr;
	std::atomic<uint64_t>* revision = nullptr;
	uint64_t expected = 0;

	Input () = default;
	Input (const Input&) = delete;
	~Input ()
	{
		av_packet_free (&packet);
		avformat_close_input (&format);
		avio_closep (&file);
	}

	static int interrupted (void* opaque)
	{
		const auto& input = *static_cast<Input*> (opaque);
		return *input.stopped || (input.revision && input.expected != *input.revision);
	}

	void open (const std::string& path, std::atomic<bool>& stop,
	           std::atomic<uint64_t>* cancel_on_change = nullptr, uint64_t serial = 0)
	{
		stamp = require_local (path);
		stopped = &stop;
		revision = cancel_on_change;
		expected = serial;
		format = avformat_alloc_context ();
		if (!format || !packet) {
			throw std::bad_alloc ();
		}
		format->interrupt_callback = {interrupted, this};
		if (avio_open2 (&file, path.c_str (), AVIO_FLAG_READ, &format->interrupt_callback, nullptr) < 0) {
			throw Error ("Не удалось открыть видео.");
		}
		format->pb = file;
		format->flags |= AVFMT_FLAG_CUSTOM_IO | AVFMT_FLAG_GENPTS;
		format->io_open = [] (AVFormatContext*, AVIOContext**, const char*, int, AVDictionary**) { return AVERROR (EACCES); };
		AVDictionary* opts = nullptr;
		av_dict_set (&opts, "format_whitelist", "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,avi,mpeg,mpegts,flv,ogg,mxf,asf,dv,nut,rm,mjpeg,h264,hevc", 0);
		av_dict_set (&opts, "protocol_whitelist", "file", 0);
		av_dict_set (&opts, "max_streams", "128", 0);
		const int err = avformat_open_input (&format, nullptr, nullptr, &opts);
		av_dict_free (&opts);
		if (err < 0) {
			throw Error ("Не удалось распознать локальный видеоконтейнер.");
		}
		for (unsigned i = 0; i < format->nb_streams; ++i) {
			AVStream* s = format->streams[i];
			if (s->codecpar->codec_type == AVMEDIA_TYPE_AUDIO) {
				s->discard = AVDISCARD_ALL;
			}
		}
		if (avformat_find_stream_info (format, nullptr) < 0) {
			throw Error ("Не удалось прочитать параметры потока.");
		}
	}

	bool read (int index)
	{
		do {
			if (interrupted (this)) return false;
			av_packet_unref (packet);
			const int err = av_read_frame (format, packet);
			if (err == AVERROR_EOF) {
				return false;
			}
			if (err < 0) {
				throw Error ("Ошибка чтения видеоконтейнера.");
			}
		} while (packet->stream_index != index);
		return true;
	}
};

struct Decoder {
	AVCodecContext* codec = nullptr;

	Decoder () = default;
	Decoder (const Decoder&) = delete;
	~Decoder () { avcodec_free_context (&codec); }

	void open (AVStream* stream)
	{
		const auto* implementation = avcodec_find_decoder (stream->codecpar->codec_id);
		if (!implementation || !(codec = avcodec_alloc_context3 (implementation)) ||
		    avcodec_parameters_to_context (codec, stream->codecpar) < 0) {
			throw Error ("Нет декодера для выбранного потока.");
		}
		codec->thread_count = 2;
		codec->max_pixels = 8192 * 4320;
		codec->pkt_timebase = stream->time_base;
		if (avcodec_open2 (codec, implementation, nullptr) < 0) {
			throw Error ("Не удалось запустить декодер.");
		}
	}
};

bool
supported_caption (AVCodecID id)
{
	return id == AV_CODEC_ID_ASS || id == AV_CODEC_ID_SSA || id == AV_CODEC_ID_SUBRIP ||
	       id == AV_CODEC_ID_SRT || id == AV_CODEC_ID_MOV_TEXT || id == AV_CODEC_ID_WEBVTT;
}

struct Movie {
	Input input;
	Decoder decoder;
	AVStream* video = nullptr;
	std::vector<int> subtitles;
	std::vector<std::string> labels;
	/* Keep the decoder at the newest frame. The displayed frame may be a
	 * few steps behind it. These slots own their frames, current is an alias. */
	AVFrame* latest = av_frame_alloc ();
	std::array<AVFrame*, 4> recent {};
	AVFrame* current = latest;
	AVFrame* next = av_frame_alloc ();
	SwsContext* scaler = nullptr;
	int64_t origin = 0, duration = 0, previous = -1;
	bool draining = false;
#ifdef DAWLAB_MONITOR_DECODER_ONLY
	size_t seek_count = 0;
#endif

	~Movie ()
	{
		for (auto& frame : recent) {
			av_frame_free (&frame);
		}
		av_frame_free (&latest);
		av_frame_free (&next);
		sws_freeContext (scaler);
	}

	void open (const std::string& path, std::atomic<bool>& stop)
	{
		input.open (path, stop);
		auto* format = input.format;
		const int index = av_find_best_stream (format, AVMEDIA_TYPE_VIDEO, -1, -1, nullptr, 0);
		if (index < 0 || !current || !next || (format->streams[index]->disposition & AV_DISPOSITION_ATTACHED_PIC)) {
			throw Error ("В файле нет видеодорожки.");
		}
		video = format->streams[index];
		decoder.open (video);
		origin = video->start_time == AV_NOPTS_VALUE ? 0 : video->start_time;
		if (video->duration > 0) {
			duration = video->duration;
		} else if (format->duration > 0) {
			duration = av_rescale_q (format->duration, micros, video->time_base);
		}
		for (unsigned i = 0; i < format->nb_streams; ++i) {
			AVStream* stream = format->streams[i];
			if (stream == video) {
				continue;
			}
			stream->discard = AVDISCARD_ALL;
			auto id = stream->codecpar->codec_id;
			if (stream->codecpar->codec_type != AVMEDIA_TYPE_SUBTITLE || !supported_caption (id) || !avcodec_find_decoder (id)) {
				continue;
			}
			std::string label = std::to_string (i) + " · " + avcodec_get_name (id);
			for (auto* key : {"language", "title"}) {
				const auto* entry = av_dict_get (stream->metadata, key, nullptr, 0);
				if (entry && g_utf8_validate (entry->value, -1, nullptr)) {
					label += " · " + std::string (entry->value);
				}
			}
			labels.push_back (Glib::ustring (label).substr (0, 40));
			subtitles.push_back (i);
		}
	}

	bool receive ()
	{
		for (;;) {
			int err = avcodec_receive_frame (decoder.codec, next);
			if (!err) {
				auto pts = next->best_effort_timestamp;
				if (pts == AV_NOPTS_VALUE) {
					pts = latest->data[0] ? latest->pts + std::max<int64_t> (1, latest->duration) : origin;
				}
				next->pts = pts;
				return true;
			}
			if (err == AVERROR_EOF) {
				return false;
			}
			if (err != AVERROR (EAGAIN) || draining) {
				throw Error ("Ошибка декодирования видеокадра.");
			}
			draining = !input.read (video->index);
			if (avcodec_send_packet (decoder.codec, draining ? nullptr : input.packet) < 0) {
				throw Error ("Не удалось декодировать видеопакет.");
			}
		}
	}

	void clear_recent ()
	{
		for (auto* frame : recent) {
			if (frame) av_frame_unref (frame);
		}
	}

	static bool fits (const AVFrame* frame)
	{
		/* Do not pin hardware surfaces or retain large planes. Limit the
		 * referenced video and side data buffers to 16 MiB per slot. */
		if (!frame->buf[0] || frame->hw_frames_ctx || frame->nb_extended_buf ||
		    frame->opaque_ref) {
			return false;
		}
		size_t left = 16 * 1024 * 1024;
		for (auto* buf : frame->buf) {
			if (!buf) continue;
			if (buf->size > left) return false;
			left -= buf->size;
		}
		for (int i = 0; i < frame->nb_side_data; ++i) {
			auto* buf = frame->side_data[i]->buf;
			if (!buf || buf->size > left) return false;
			left -= buf->size;
		}
		return true;
	}

	void advance ()
	{
		/* Keep only one contiguous run with strictly increasing PTS. Move
		 * existing references, without copying pixels or converting skips. */
		if (latest->data[0] && latest->pts < next->pts && fits (latest)) {
			auto& slot = recent.back ();
			if (!slot) slot = av_frame_alloc ();
			if (slot) {
				av_frame_unref (slot);
				av_frame_move_ref (slot, latest);
				std::rotate (recent.begin (), recent.end () - 1, recent.end ());
			} else {
				clear_recent ();
			}
		} else {
			clear_recent ();
		}
		av_frame_unref (latest);
		av_frame_move_ref (latest, next);
	}

	void seek (int64_t pts)
	{
#ifdef DAWLAB_MONITOR_DECODER_ONLY
		++seek_count;
#endif
		if (av_seek_frame (input.format, video->index, pts, AVSEEK_FLAG_BACKWARD) < 0) {
			throw Error ("Не удалось перейти к выбранному времени.");
		}
		avcodec_flush_buffers (decoder.codec);
		clear_recent ();
		av_frame_unref (latest);
		current = latest;
		av_frame_unref (next);
		draining = false;
	}

	/* Look one frame ahead. Never use a nominal fps to guess which frame
	 * covers the playhead, even for irregular timestamps and reordered B-frames. */
	int64_t relative_ticks (int64_t us) const
	{
		const auto ticks = av_rescale_q_rnd (std::max<int64_t> (0, us), micros, video->time_base, AV_ROUND_DOWN);
		return duration > 0 ? std::min (ticks, duration - 1) : ticks;
	}

	bool locate (int64_t us, std::atomic<bool>& stop)
	{
		const auto ticks = relative_ticks (us);
		const int64_t target = av_sat_add64 (origin, ticks);
		const auto before = current->data[0] ? current->pts : AV_NOPTS_VALUE;
		/* Covers reverse steps, a return to the decoding frontier, and
		 * long VFR holds. Captions are still evaluated on every request. */
		if (!stop && latest->data[0] && (next->data[0] ? target < next->pts : draining)) {
			AVFrame* candidate = latest;
			for (auto* frame : recent) {
				if (candidate->pts <= target || !frame || !frame->data[0]) break;
				candidate = frame;
			}
			if (candidate->pts <= target) {
				current = candidate;
				previous = ticks;
				return current->pts != before;
			}
		}
		current = latest;
		const auto gap = av_rescale_q (1500000, micros, video->time_base);
		/* Even a multi-second jump can land on the predecoded next frame. */
		const bool ahead = ticks - std::max<int64_t> (0, previous) > gap;
		bool jumped = (previous >= 0 && ticks < previous && target < before) ||
		              (ahead && (!next->data[0] || target != next->pts));
		bool advanced = false;
		if (jumped) {
			seek (target);
		}
		while (!stop) {
			if (!next->data[0] && !receive ()) {
				if (!current->data[0] && jumped && target != origin) {
					seek (origin);
					jumped = false;
					continue;
				}
				break;
			}
			if (current->data[0] && next->pts > target) {
				break;
			}
			advance ();
			advanced = true;
		}
		if (!current->data[0] || stop) {
			throw Error ("Нет видеокадров для показа.");
		}
		previous = ticks;
		return jumped || advanced || current->pts != before;
	}

	std::shared_ptr<Picture> convert (int w, int h)
	{
		auto aspect = av_guess_sample_aspect_ratio (input.format, video, current);
		double ratio = static_cast<double> (current->width) / current->height;
		if (aspect.num > 0 && aspect.den > 0) {
			ratio *= av_q2d (aspect);
		}
		return convert (w, h, current, ratio, scaler, false);
	}

	static std::shared_ptr<Picture> convert (int w, int h, AVFrame* frame, double ratio, SwsContext*& scaler, bool jpeg)
	{
		w = std::clamp (w, 2, 2048);
		h = std::clamp (h, 2, 1152);
		w = std::max (2, int (std::min<double> (w, h * ratio)));
		h = std::max (2, int (std::min<double> (h, w / ratio)));
		/* MJPEG returns the deprecated YUVJ420P on some FFmpeg versions.
		 * Use the matching plane layout and specify full range explicitly. */
		const auto format = jpeg ? AV_PIX_FMT_YUV420P : AVPixelFormat (frame->format);
		scaler = sws_getCachedContext (scaler, frame->width, frame->height, format,
		                               w, h, AV_PIX_FMT_0RGB32, SWS_BILINEAR, nullptr, nullptr, nullptr);
		if (!scaler) {
			throw Error ("Не удалось преобразовать цвета видеокадра.");
		}
		if (jpeg) {
			const auto* matrix = sws_getCoefficients (SWS_CS_DEFAULT);
			if (sws_setColorspaceDetails (scaler, matrix, 1, matrix, 1, 0, 1 << 16, 1 << 16) < 0) {
				throw Error ("Не удалось установить цветовой диапазон прокси.");
			}
		}
		auto picture = std::make_shared<Picture> ();
		picture->width = w;
		picture->height = h;
		picture->pitch = (w + 15) & ~15;
		picture->pixels.resize (picture->pitch * h + 16);
		uint8_t* dst[] = {reinterpret_cast<uint8_t*> (picture->pixels.data ()), nullptr, nullptr, nullptr};
		int strides[] = {picture->pitch * 4, 0, 0, 0};
		if (sws_scale (scaler, frame->data, frame->linesize, 0, frame->height, dst, strides) != h) {
			throw Error ("Не удалось масштабировать видео.");
		}
		return picture;
	}
};

#ifdef DAWLAB_LOCAL_PROXY
} // namespace
#include "lab_monitor_proxy.h"
namespace {
#endif

struct Captions {
	ASS_Library* library = ass_library_init ();
	ASS_Track* track = nullptr;
	ASS_Renderer* renderer = nullptr;

	~Captions ()
	{
		if (track) ass_free_track (track);
		if (renderer) ass_renderer_done (renderer);
		if (library) ass_library_done (library);
	}

	void document (std::string data)
	{
		if (data.empty () || data.size () > document_limit) {
			throw Error ("Нужны непустые субтитры до 32 МиБ.");
		}
		if (g_str_has_prefix (data.c_str (), "\xff\xfe") || g_str_has_prefix (data.c_str (), "\xfe\xff")) {
			gsize count = 0;
			auto* utf8 = g_convert (data.data (), data.size (), "UTF-8", "UTF-16", nullptr, &count, nullptr);
			if (!utf8) {
				throw Error ("Ошибка кодировки UTF-16.");
			}
			data.assign (utf8, count);
			g_free (utf8);
		}
		if (!g_utf8_validate (data.data (), data.size (), nullptr)) {
			throw Error ("Сохраните файл в UTF-8 или UTF-16 с BOM.");
		}
		/* Preserve the entire ASS/SSA script, including karaoke and positioning.
		 * Convert only plain SubRip dialogue into timed libass events. */
		if (data.find ("-->") == std::string::npos || data.find ("[Events]") != std::string::npos) {
			track = ass_read_memory (library, data.data (), data.size (), nullptr);
			return;
		}
		std::vector<Dubbing::Cue> rows;
		std::string error;
		if (!Dubbing::parse (data, rows, error)) {
			throw Error (error);
		}
		static const char header[] =
		    "[Script Info]\nScriptType: v4.00+\nPlayResX: 1280\nPlayResY: 720\n"
		    "[V4+ Styles]\n"
		    "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n"
		    "Style: Default,DejaVu Sans,42,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,2,1,2,48,48,34,1\n"
		    "[Events]\n"
		    "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";
		track = ass_new_track (library);
		if (!track) throw std::bad_alloc ();
		ass_process_codec_private (track, header, sizeof (header) - 1);
		size_t order = 0;
		for (const auto& cue : rows) {
			std::string event = std::to_string (order++) + ",0,Default,,0,0,0,,";
			for (char c : cue.text) {
				if (c == '\n') {
					event += "\\N";
				} else if (c == '{' || c == '}') {
					event += c == '{' ? "｛" : "｝";
				} else {
					event += c;
				}
			}
			ass_process_chunk (track, event.data (), event.size (), cue.start_ms, cue.end_ms - cue.start_ms);
		}
	}

	/* Index the selected text stream once, independently of video seeking.
	 * A seek into the middle of a long line must keep that line visible. */
	void embedded (const Request& req, Movie& movie, std::atomic<bool>& stop, std::atomic<uint64_t>& revision)
	{
		const auto& ids = movie.subtitles;
		if (req.stream_id >= 0 && std::find (ids.begin (), ids.end (), req.stream_id) == ids.end ()) {
			throw Error ("Сохранённый поток недоступен. Выберите субтитры.");
		}
		const unsigned index = req.stream_id >= 0 ? req.stream_id : ids.at (req.source - Embedded);
		Input input;
		input.open (req.video, stop, &revision, req.revision);
		if (index >= input.format->nb_streams || !supported_caption (input.format->streams[index]->codecpar->codec_id)) {
			throw Error ("Выбранная дорожка недоступна.");
		}
		for (unsigned i = 0; i < input.format->nb_streams; ++i) {
			if (i != index) input.format->streams[i]->discard = AVDISCARD_ALL;
		}
		auto* stream = input.format->streams[index];
		Decoder decoder;
		decoder.open (stream);
		track = ass_new_track (library);
		if (!track) throw std::bad_alloc ();
		ass_process_codec_private (track, reinterpret_cast<char*> (decoder.codec->subtitle_header), decoder.codec->subtitle_header_size);
		const auto start = av_rescale_q (movie.origin, movie.video->time_base, millis);
		size_t total = 0;
		while (!stop && req.revision == revision && input.read (index)) {
			const auto* packet = input.packet;
			total += packet->size;
			if (total > document_limit || track->n_events >= 100000) {
				throw Error ("Встроенные субтитры слишком велики.");
			}
			if (packet->pts == AV_NOPTS_VALUE) continue;
			AVSubtitle sub {};
			int got = 0;
			const int err = avcodec_decode_subtitle2 (decoder.codec, &sub, &got, packet);
			if (err >= 0 && got) {
				auto pts = av_rescale_q (packet->pts, stream->time_base, millis) - start;
				auto duration = av_rescale_q (packet->duration, stream->time_base, millis);
				if (duration <= 0) duration = int64_t (sub.end_display_time) - sub.start_display_time;
				for (unsigned i = 0; i < sub.num_rects; ++i) {
					const char* text = sub.rects[i]->ass;
					if (text && duration > 0) {
						ass_process_chunk (track, text, std::strlen (text), pts + sub.start_display_time, duration);
					}
				}
			}
			avsubtitle_free (&sub);
		}
	}

	void open (const Request& req, Movie& movie, std::atomic<bool>& stop, std::atomic<uint64_t>& revision)
	{
		if (!library) throw std::bad_alloc ();
		ass_set_message_cb (library, [] (int, const char*, va_list, void*) {}, nullptr);
		ass_set_extract_fonts (library, 1);
		size_t font_bytes = 0;
		for (unsigned i = 0; i < movie.input.format->nb_streams; ++i) {
			const auto* par = movie.input.format->streams[i]->codecpar;
			if ((par->codec_id == AV_CODEC_ID_TTF || par->codec_id == AV_CODEC_ID_OTF) &&
			    par->extradata_size > 0 && (font_bytes += par->extradata_size) <= document_limit) {
				const std::string name = "font" + std::to_string (i) + (par->codec_id == AV_CODEC_ID_TTF ? ".ttf" : ".otf");
				ass_add_font (library, name.c_str (), reinterpret_cast<const char*> (par->extradata), par->extradata_size);
			}
		}
		if (req.source == Project) {
			if (!req.project) throw Error ("В проекте нет реплик.");
			document (*req.project);
		} else if (req.source == External) {
			require_local (req.external);
			std::ifstream file (req.external, std::ios::binary | std::ios::ate);
			const std::streamoff size = file.tellg ();
			if (size <= 0 || size > std::streamoff (document_limit)) {
				throw Error ("Нужен файл субтитров до 32 МиБ.");
			}
			std::string data (size, '\0');
			if (!file.seekg (0).read (data.data (), size)) throw Error ("Не удалось прочитать субтитры.");
			document (std::move (data));
		} else {
			embedded (req, movie, stop, revision);
		}
		if (!track || !track->n_events) throw Error ("Не удалось загрузить реплики.");
		renderer = ass_renderer_init (library);
		if (!renderer) throw Error ("Не удалось запустить libass.");
		ass_set_cache_limits (renderer, 3000, 64);
		ass_set_fonts (renderer, nullptr, "sans-serif", ASS_FONTPROVIDER_AUTODETECT, nullptr, 1);
	}

	static void blend (Picture& frame, ASS_Image* image)
	{
		for (; image; image = image->next) {
			const int left = image->dst_x, top = image->dst_y;
			if (left < 0 || top < 0 || image->w > frame.width - left || image->h > frame.height - top) continue;
			const uint32_t color = image->color >> 8;
			const unsigned opacity = 255 - (image->color & 255);
			for (int y = 0; y < image->h; ++y) {
				auto* pixel = frame.pixels.data () + (top + y) * frame.pitch + left;
				auto* alpha = image->bitmap + y * image->stride;
				for (int x = 0; x < image->w; ++x) {
					const unsigned a = (opacity * alpha[x] + 127) / 255;
					if (!a) continue;
					uint32_t out = 0;
					for (unsigned shift : {0, 8, 16}) {
						const unsigned src = (color >> shift) & 255;
						const unsigned dst = (pixel[x] >> shift) & 255;
						out |= ((src * a + dst * (255 - a) + 127) / 255) << shift;
					}
					pixel[x] = out;
				}
			}
		}
	}
};

struct Playback {
	std::unique_ptr<Movie> movie;
	std::string loaded_video;
	std::unique_ptr<Captions> captions;
	std::shared_ptr<Picture> base;
	std::string warning;
	Request last;

#ifdef DAWLAB_LOCAL_PROXY
	std::unique_ptr<Proxy::Job> proxy;
	std::string proxy_error;
	bool using_proxy = false;

	void reset_proxy ()
	{
		proxy.reset ();
		proxy_error.clear ();
		if (using_proxy) base.reset ();
		using_proxy = false;
	}

	bool proxy_frame (const Request& request, bool resized, bool& changed)
	{
		if (!request.proxy || !proxy_error.empty ()) return false;
		try {
			if (!proxy) {
				proxy.reset (new Proxy::Job (request.video, *movie, request.proxy));
				return false;
			}
			if (!proxy->done) return false;
			if (!proxy->error.empty ()) throw Error (proxy->error);
			auto& cache = proxy->cache;
			const auto target = av_sat_add64 (movie->origin, movie->relative_ticks (request.position));
			changed = cache.locate (target) || !using_proxy || !base || resized;
			if (changed) base = Movie::convert (request.width, request.height, cache.frame, cache.ratio (), cache.scaler, true);
			using_proxy = true;
			return true;
		} catch (const std::exception& e) {
			/* The original decoder and its four recent frames are still
			 * positioned independently. Retry this same request below. */
			proxy_error = e.what ();
			proxy.reset ();
			using_proxy = false;
			base.reset ();
			return false;
		}
	}
#endif

	Result render (const Request& request, std::atomic<bool>& stop, std::atomic<uint64_t>& revision)
	{
		/* Do not reopen an obsolete source while the next selection is queued. */
		if (stop || request.revision != revision) return {};
		const bool reset = request.revision != last.revision;
		const bool resized = request.width != last.width || request.height != last.height;
#ifdef DAWLAB_LOCAL_PROXY
		const bool selected = last.video_selection != request.video_selection;
		if (selected || loaded_video != request.video || last.proxy != request.proxy) {
			reset_proxy ();
			/* Re-selecting a replaced file at the same path must also
			 * refresh the original demuxer and its embedded tracks, even
			 * with proxy off. A caption edit is not a new selection. */
			if (selected && movie && loaded_video == request.video &&
			    !Proxy::unchanged (loaded_video, movie->input.stamp)) movie.reset ();
		}
#endif
		if (!movie || loaded_video != request.video) {
			movie.reset (new Movie);
			movie->open (request.video, stop);
			loaded_video = request.video;
			base.reset ();
		}
		if (reset) {
			captions.reset ();
			warning.clear ();
			if (request.source != NoCaptions) {
				try {
					captions.reset (new Captions);
					captions->open (request, *movie, stop, revision);
				} catch (const std::exception& e) {
					captions.reset ();
					warning = e.what ();
				}
			}
		}
		if (stop || request.revision != revision) return {};
		bool changed = false;
		int storage_width, storage_height;
#ifdef DAWLAB_LOCAL_PROXY
		if (proxy_frame (request, resized, changed)) {
			storage_width = proxy->cache.info.width;
			storage_height = proxy->cache.info.height;
		} else
#endif
		{
			changed = movie->locate (request.position, stop) || !base || resized;
			if (changed) base = movie->convert (request.width, request.height);
			storage_width = movie->current->width;
			storage_height = movie->current->height;
		}
		int redraw = 0;
		ASS_Image* overlay = nullptr;
		if (captions) {
			if (changed || reset) {
				ass_set_frame_size (captions->renderer, base->width, base->height);
				ass_set_storage_size (captions->renderer, storage_width, storage_height);
			}
			/* A movie can start after session zero. Truncating a negative relative
			 * position towards zero would reveal a cue up to 999 us early. */
			const int64_t at = av_rescale_rnd (request.position, 1, 1000, AV_ROUND_DOWN);
			overlay = ass_render_frame (captions->renderer, captions->track, at - request.offset, &redraw);
		}
		const bool toggled = last.proxy != request.proxy;
		last = request;
		Result result;
		result.revision = request.revision;
		if (changed || reset || redraw || toggled) {
			result.tracks = movie->labels;
			result.stream_ids = movie->subtitles;
			result.message = warning;
#ifdef DAWLAB_LOCAL_PROXY
			if (request.proxy) {
				if (!proxy_error.empty ()) {
					result.message = "Оригинал. " + proxy_error + (warning.empty () ? "" : " " + warning);
				} else {
					result.proxy_note = using_proxy ? "Прокси включён." : "Подготовка прокси… Показан оригинал.";
				}
			}
#endif
			result.picture = base;
			if (overlay) {
				result.picture = std::make_shared<Picture> (*base);
				Captions::blend (*result.picture, overlay);
			}
		}
		return result;
	}
};

} // namespace

#ifndef DAWLAB_MONITOR_DECODER_ONLY
namespace {
constexpr char monitor_node[] = "DAWLabMonitor";

/* A session can come from someone else. Inspect the string only, without
 * stat(), a chooser or a URI resolver, until the user accepts these paths. */
std::string
local_path (const std::string& path)
{
	if (path.size () > 4096 || !g_path_is_absolute (path.c_str ()) ||
	    path.compare (0, 2, "//") == 0 || path.compare (0, 2, "\\\\") == 0 ||
	    !g_utf8_validate (path.data (), path.size (), nullptr)) {
		return {};
	}
	for (const char* p = path.c_str (); *p; p = g_utf8_next_char (p)) {
		const auto c = g_utf8_get_char (p);
		if (g_unichar_iscntrl (c) || (c >= 0x2028 && c <= 0x202e) || (c >= 0x2066 && c <= 0x2069)) return {};
	}
	return path;
}
} // namespace

struct LabMonitor::Impl {
	LabMonitor& window;
	Gtk::DrawingArea screen;
	Gtk::VBox panel;
	Gtk::FileChooserButton video {"Открыть локальное видео"};
	Gtk::FileFilter caption_filter;
	Gtk::FileChooserButton external {"Выбрать внешние субтитры"};
	Gtk::HBox saved_files {false, 8};
	Gtk::Label saved_paths;
	Gtk::Button restore {"Открыть сохранённые файлы"};
	Gtk::ComboBoxText sources;
	ProxyToken proxy_token;
#ifdef DAWLAB_LOCAL_PROXY
	Gtk::CheckButton proxy {"Прокси"};
#endif
	Gtk::CheckButton above {"Поверх окон"};
	Gtk::CheckButton compact {"Без рамки"};
	Gtk::SpinButton start;
	Gtk::Label status;
	std::vector<std::string> labels;
	std::vector<int> stream_ids;
	std::string saved_video, saved_external; // untrusted, never passed to the worker
	std::string video_path, external_path;   // explicitly selected or accepted
	std::shared_ptr<Picture> picture;
	std::shared_ptr<const std::string> project;
	int64_t project_offset = 0;
	bool updating = false;
	int choice = -1; // automatic, CaptionSource, or Embedded + container stream ID
	bool want_compact = false;
	int normal_width = 720;
	int normal_height = 535;
	sigc::connection timer;
	sigc::connection save_timer;

	/* The worker receives only immutable snapshots, not the session or any
	 * GTK object. One pending request and one result bound the queue on seeks. */
	std::thread worker;
	std::mutex mutex;
	std::condition_variable wake;
	std::atomic<bool> stop {false};
	std::atomic<uint64_t> revision {1};
	uint64_t video_selection = 0;
	Request pending;
	Result completed;
	bool queued = false;

	Impl (LabMonitor& owner, ARDOUR::Session& session)
		: window (owner)
	{
		using namespace Gtk;
		window.set_default_size (720, 535);
		window.set_border_width (0);
		window.set_keep_above (true);
		window.get_vbox ()->set_spacing (0);
		window.get_vbox ()->set_border_width (0);
		screen.set_size_request (160, 90);
		screen.add_events (Gdk::BUTTON_PRESS_MASK);
		screen.signal_expose_event ().connect ([this] (GdkEventExpose*) { return draw (); });
		screen.signal_button_press_event ().connect ([this] (GdkEventButton* e) { return button (e); });
		screen.signal_size_allocate ().connect ([this] (Allocation&) { if (compact.get_active ()) shape (); });
		window.get_vbox ()->pack_start (screen);
		window.get_vbox ()->pack_start (panel, PACK_SHRINK);
		panel.set_border_width (8);
		panel.set_spacing (6);
		saved_paths.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
		saved_paths.set_ellipsize (Pango::ELLIPSIZE_MIDDLE);
		saved_files.pack_start (saved_paths);
		saved_files.pack_start (restore, PACK_SHRINK);
		saved_files.show_all ();
		saved_files.set_no_show_all (true);
		panel.pack_start (saved_files, PACK_SHRINK);
		video.set_local_only (true);
		video.set_width_chars (12);
		above.set_active (true);
		compact.set_sensitive (false);
		compact.set_tooltip_text ("Вернуть панель можно правым щелчком по видео или клавишей Esc.");
		HBox* files = manage (new HBox (false, 8));
		files->pack_start (*manage (new Label ("Видео")), PACK_SHRINK);
		files->pack_start (video);
#ifdef DAWLAB_LOCAL_PROXY
		proxy.set_tooltip_text ("Создать или открыть локальную видеокопию до 960×540. Кэш до 8 ГиБ. Снимите флажок для отмены и показа оригинала.");
		files->pack_start (proxy, PACK_SHRINK);
		proxy.signal_toggled ().connect ([this] () { renew_proxy (); });
#endif
		files->pack_start (above, PACK_SHRINK);
		files->pack_start (compact, PACK_SHRINK);
		panel.pack_start (*files, PACK_SHRINK);

		external.set_local_only (true);
		external.set_width_chars (12);
		caption_filter.set_name ("Субтитры ASS, SSA и SRT");
		caption_filter.add_custom (FILE_FILTER_FILENAME, [] (const FileFilter::Info& info) {
			auto name = info.filename.lowercase ();
			return name.size () >= 4 && (name.substr (name.size () - 4) == ".ass" || name.substr (name.size () - 4) == ".ssa" || name.substr (name.size () - 4) == ".srt");
		});
		external.add_filter (caption_filter);
		external.set_tooltip_text ("Выбрать отдельный файл ASS, SSA или SRT только для монитора.");
		HBox* tracks = manage (new HBox (false, 8));
		tracks->pack_start (*manage (new Label ("Субтитры")), PACK_SHRINK);
		tracks->pack_start (sources, PACK_SHRINK);
		tracks->pack_start (external);
		panel.pack_start (*tracks, PACK_SHRINK);

		start.set_range (-86400, 86400);
		start.set_increments (0.001, 1);
		start.set_digits (3);
		start.set_numeric (true);
		start.set_width_chars (11);
		start.set_tooltip_text ("Время начала видео на шкале сессии. Реплики проекта остаются привязаны к шкале сессии.");
		status.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
		status.set_ellipsize (Pango::ELLIPSIZE_END);
		notice ("Выберите видео. Монитор работает без звука.");
		HBox* timing = manage (new HBox (false, 8));
		timing->pack_start (*manage (new Label ("Начало видео, с")), PACK_SHRINK);
		timing->pack_start (start, PACK_SHRINK);
		timing->pack_start (status);
		panel.pack_start (*timing, PACK_SHRINK);
		window.add_button ("_Закрыть", RESPONSE_CLOSE);

		if (auto* node = session.instant_xml (monitor_node)) {
			node->get_property ("video", saved_video);
			node->get_property ("external", saved_external);
			saved_video = local_path (saved_video);
			saved_external = local_path (saved_external);
			node->get_property ("source", choice);
			if (choice < -1 || choice >= Embedded + 128 || (choice >= Embedded && saved_video.empty ())) choice = -1;
			int64_t ms = 0;
			bool on_top = true;
			node->get_property ("start-ms", ms);
			node->get_property ("above", on_top);
			node->get_property ("compact", want_compact);
			start.set_value (std::clamp<int64_t> (ms, -86400000, 86400000) / 1000.);
			above.set_active (on_top);
			window.set_keep_above (on_top);
		}
		update_saved_paths ();
		update_sources ();
		restore.signal_clicked ().connect ([this] () {
			if (!saved_video.empty ()) {
				video_path.swap (saved_video);
				++video_selection;
				renew_proxy ();
				video.set_filename (video_path);
			}
			if (!saved_external.empty ()) {
				external_path.swap (saved_external);
				external.set_filename (external_path);
			}
			update_saved_paths ();
			changed ();
			begin ();
		});
		video.signal_file_set ().connect ([this] () {
			video_path = video.get_filename ();
			++video_selection;
			renew_proxy ();
			saved_video.clear ();
			update_saved_paths ();
			if (choice >= Embedded) choice = -1;
			labels.clear ();
			stream_ids.clear ();
			update_sources ();
			picture.reset ();
			screen.queue_draw ();
			compact.set_sensitive (false);
			save_later ();
			changed ();
			begin ();
		});
		external.signal_file_set ().connect ([this] () {
			external_path = external.get_filename ();
			saved_external.clear ();
			update_saved_paths ();
			choice = External;
			update_sources ();
			save_later ();
			changed ();
		});
		sources.signal_changed ().connect ([this] () {
			const int row = sources.get_active_row_number ();
			if (updating || row < 0 || row >= Embedded + int (stream_ids.size ())) return;
			const bool placeholder = choice >= Embedded && std::find (stream_ids.begin (), stream_ids.end (), choice - Embedded) == stream_ids.end ();
			choice = row < Embedded ? row : Embedded + stream_ids[row - Embedded];
			if (placeholder) update_sources ();
			save_later ();
			changed ();
		});
		start.signal_value_changed ().connect ([this] () { save_later (); });
		above.signal_toggled ().connect ([this] () {
			window.set_keep_above (above.get_active ());
			save_later ();
		});
		compact.signal_toggled ().connect ([this] () {
			const bool show = !compact.get_active ();
			if (!updating) {
				want_compact = !show;
				save_later ();
			}
			if (!show) window.get_size (normal_width, normal_height);
			window.set_decorated (show);
			panel.set_visible (show);
			window.get_action_area ()->set_visible (show);
			if (show) {
				window.resize (normal_width, normal_height);
			} else if (picture) {
				window.resize (picture->width, picture->height);
			}
			shape ();
		});
	}

	~Impl () { end (); }

	void update_saved_paths ()
	{
		std::string paths;
		if (!saved_video.empty ()) paths = "Видео  " + saved_video;
		if (!saved_external.empty ()) {
			if (!paths.empty ()) paths += "\n";
			paths += "Субтитры  " + saved_external;
		}
		saved_paths.set_text (paths);
		saved_paths.set_tooltip_text (paths);
		saved_files.set_visible (!paths.empty ());
	}

	void save_later ()
	{
		save_timer.disconnect ();
		save_timer = Glib::signal_timeout ().connect ([this] () {
			save ();
			return false;
		}, 500);
	}

	void save ()
	{
		auto* session = window.session ();
		if (!session || !session->writable ()) return;
		auto* previous = session->instant_xml (monitor_node);
		if (!previous && video_path.empty () && external_path.empty () && choice < 0 &&
		    start.get_value () == 0 && above.get_active () && !want_compact) return;
		XMLNode node (monitor_node);
		node.set_property ("video", saved_video.empty () ? local_path (video_path) : saved_video);
		node.set_property ("external", saved_external.empty () ? local_path (external_path) : saved_external);
		node.set_property ("source", choice);
		node.set_property ("start-ms", int64_t (std::llround (start.get_value () * 1000.)));
		node.set_property ("above", above.get_active ());
		node.set_property ("compact", want_compact);
		if (!previous || *previous != node) {
			/* Session-local window settings. Never copy file paths into the
			 * global configuration or mark the audio session dirty. */
			session->add_instant_xml (node, false);
		}
	}

	void notice (const std::string& text)
	{
		if (status.get_text ().raw () == text) return;
		status.set_text (text);
		status.set_tooltip_text (text);
	}

	void update_sources ()
	{
		updating = true;
		sources.remove_all ();
		sources.append ("Выключены");
		sources.append ("Реплики проекта");
		sources.append ("Внешний файл");
		for (const auto& label : labels) sources.append (label);
		int row = choice < 0 ? (project ? Project : NoCaptions) : choice;
		if (choice >= Embedded) {
			const auto it = std::find (stream_ids.begin (), stream_ids.end (), choice - Embedded);
			row = Embedded + int (it - stream_ids.begin ());
			if (it == stream_ids.end ()) sources.append ("Поток " + std::to_string (choice - Embedded) + " · не загружен");
		}
		sources.set_active (row);
		updating = false;
	}

	void shape ()
	{
		auto win = window.get_window ();
		if (!win) return;
		if (!compact.get_active ()) {
			gdk_window_shape_combine_region (win->gobj (), nullptr, 0, 0);
			return;
		}
		const int w = window.get_width (), h = window.get_height (), r = 12;
		if (w <= 2 * r || h <= 2 * r) return;
		Gdk::Region region (Gdk::Rectangle (0, r, w, h - 2 * r));
		for (int y = 0; y < r; ++y) {
			const int x = r - int (std::sqrt (r * r - (r - y - 0.5) * (r - y - 0.5)));
			region.union_with_rect (Gdk::Rectangle (x, y, w - 2 * x, 1));
			region.union_with_rect (Gdk::Rectangle (x, h - y - 1, w - 2 * x, 1));
		}
		win->shape_combine_region (region, 0, 0);
	}

	bool button (GdkEventButton* e)
	{
		if (e->button == 3 && compact.get_sensitive ()) {
			compact.set_active (!compact.get_active ());
			return true;
		}
		if (e->button == 1 && compact.get_active ()) {
			if (e->x > screen.get_width () - 24 && e->y > screen.get_height () - 24) {
				window.begin_resize_drag (Gdk::WINDOW_EDGE_SOUTH_EAST, 1, e->x_root, e->y_root, e->time);
			} else {
				window.begin_move_drag (1, e->x_root, e->y_root, e->time);
			}
			return true;
		}
		return false;
	}

	bool draw ()
	{
		auto cr = screen.get_window ()->create_cairo_context ();
		cr->set_source_rgb (0, 0, 0);
		cr->paint ();
		if (!picture) return true;
		auto& p = *picture;
		auto frame = Cairo::ImageSurface::create (reinterpret_cast<unsigned char*> (p.pixels.data ()), Cairo::FORMAT_RGB24, p.width, p.height, p.pitch * 4);
		const double scale = std::min (double (screen.get_width ()) / p.width, double (screen.get_height ()) / p.height);
		cr->translate ((screen.get_width () - scale * p.width) / 2, (screen.get_height () - scale * p.height) / 2);
		cr->scale (scale, scale);
		cr->set_source (frame, 0, 0);
		cr->paint ();
		return true;
	}

	void changed ()
	{
		++revision;
		if (!video_path.empty ()) {
			notice (sources.get_active_row_number () >= Embedded ? "Чтение встроенных субтитров…" : "Загрузка…");
		}
	}

	void renew_proxy ()
	{
#ifdef DAWLAB_LOCAL_PROXY
		if (proxy_token) *proxy_token = true;
		proxy_token = proxy.get_active () ? std::make_shared<std::atomic<bool>> (false) : nullptr;
#endif
	}

	void begin ()
	{
		if (!window.get_visible () || video_path.empty () || worker.joinable ()) return;
		if (!proxy_token) renew_proxy ();
		stop = false;
		try {
			worker = std::thread ([this] () { loop (); });
		} catch (const std::system_error&) {
			notice ("Не удалось запустить поток видео.");
			return;
		}
		timer = Glib::signal_timeout ().connect ([this] () { return tick (); }, 16);
		tick ();
	}

	void end ()
	{
		if (save_timer.connected ()) {
			save_timer.disconnect ();
			save ();
		}
		timer.disconnect ();
		if (proxy_token) *proxy_token = true;
		proxy_token.reset ();
		{
			std::lock_guard<std::mutex> lock (mutex);
			stop = true;
		}
		wake.notify_one ();
		if (worker.joinable ()) worker.join ();
		queued = false;
		pending = Request ();
		completed = Result ();
		picture.reset ();
	}

	bool tick ()
	{
		auto* session = window.session ();
		if (!session || session->sample_rate () <= 0) return true;
		const int64_t origin = std::llround (start.get_value () * 1000000.);
		const int64_t time = av_rescale (session->audible_sample (), 1000000, session->sample_rate ()) - origin;
		const int w = screen.get_width (), h = screen.get_height ();
		Result result;
		{
			std::lock_guard<std::mutex> lock (mutex);
			if (completed.revision) {
				result = std::move (completed);
				completed = Result ();
			}
			if (pending.revision != revision || pending.width != w || pending.height != h || pending.position != time ||
			    pending.proxy != proxy_token) {
				if (pending.proxy != proxy_token) {
					pending.proxy = proxy_token;
					result = Result ();
				}
				if (pending.revision != revision) {
					pending.video = video_path;
					pending.video_selection = video_selection;
					pending.external = external_path;
					pending.source = sources.get_active_row_number ();
					pending.stream_id = choice >= Embedded ? choice - Embedded : -1;
					if (choice == External && external_path.empty ()) pending.source = NoCaptions;
					pending.project = project;
					pending.revision = revision;
				}
				pending.position = time;
				pending.width = w;
				pending.height = h;
				pending.offset = pending.source == Project ? project_offset - origin / 1000 : 0;
				queued = true;
				wake.notify_one ();
			}
		}
		if (result.revision == revision) {
			if (result.picture) {
				if (labels != result.tracks || stream_ids != result.stream_ids) {
					labels = std::move (result.tracks);
					stream_ids = std::move (result.stream_ids);
					update_sources ();
				}
				if (choice == External && external_path.empty ()) {
					result.message = "Откройте сохранённые субтитры или выберите другой файл.";
				}
				picture = std::move (result.picture);
				compact.set_sensitive (true);
				screen.queue_draw ();
			}
			updating = true;
			compact.set_active (want_compact && result.message.empty () && picture);
			updating = false;
			if (!result.message.empty ()) notice (result.message);
			else if (!result.proxy_note.empty ()) notice (result.proxy_note);
			else notice ("Правая кнопка — режим без рамки. Esc — вернуть панель.");
		}
		return true;
	}

	void loop ()
	{
		Playback playback;
		uint64_t failed = 0;
		for (;;) {
			Request request;
			{
				std::unique_lock<std::mutex> lock (mutex);
				auto ready = [this] () { return stop || queued; };
#ifdef DAWLAB_LOCAL_PROXY
				/* Refresh on completion or invalidation even on pause. */
				if (playback.proxy) wake.wait_for (lock, std::chrono::milliseconds (200), ready);
				else
#endif
				wake.wait (lock, ready);
				if (stop) return;
				request = pending;
				queued = false;
			}
			if (request.revision == failed) continue;
			Result result;
			try {
				result = playback.render (request, stop, revision);
			} catch (const std::exception& e) {
				failed = result.revision = request.revision;
				result.message = e.what ();
				playback = Playback ();
			}
			if (result.picture || !result.message.empty ()) {
				std::lock_guard<std::mutex> lock (mutex);
				if (!stop && request.revision == revision && request.proxy == pending.proxy) completed = std::move (result);
			}
		}
	}
};

LabMonitor::LabMonitor (ARDOUR::Session& session)
	: ArdourDialog ("Видеомонитор", false)
	, _impl (new Impl (*this, session))
{
	set_session (&session);
	show_all_children ();
}

LabMonitor::~LabMonitor () = default;

void
LabMonitor::set_subtitles (const std::string& raw, int64_t offset_ms)
{
	auto& ui = *_impl;
	const bool same_document = ui.project ? *ui.project == raw : raw.empty ();
	if (ui.project_offset == offset_ms && same_document) return;
	if (!same_document) ui.project = raw.empty () ? nullptr : std::make_shared<const std::string> (raw);
	ui.project_offset = offset_ms;
	if (ui.choice >= 0 && ui.choice != Project) return;
	if (ui.choice < 0) ui.update_sources ();
	ui.changed ();
}

void
LabMonitor::on_show ()
{
	ArdourDialog::on_show ();
	_impl->begin ();
}

void
LabMonitor::on_hide ()
{
	_impl->end ();
	ArdourDialog::on_hide ();
}

bool
LabMonitor::on_key_press_event (GdkEventKey* event)
{
	if (event->keyval == GDK_Escape && _impl->compact.get_active ()) {
		_impl->compact.set_active (false);
		return true;
	}
	return ArdourDialog::on_key_press_event (event);
}
#endif
