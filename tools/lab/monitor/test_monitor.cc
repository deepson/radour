// SPDX-License-Identifier: GPL-3.0-or-later
// Build the actual decoder and caption compositor without the GTK window.
#define DAWLAB_MONITOR_DECODER_ONLY
#include "lab_monitor.cc"

#include <iostream>
#include <iterator>
#include <random>

namespace {

void require (bool condition, const std::string& context)
{
	if (!condition) throw std::runtime_error (context);
}

struct Preview {
	std::atomic<bool> stop {false};
	std::atomic<uint64_t> revision {0};
	Playback playback;
	Request request;
	std::shared_ptr<Picture> shown;

	explicit Preview (const std::string& path)
	{
		request.video = path;
		request.width = 640;
		request.height = 360;
		request.revision = ++revision;
	}

	bool frame (int64_t us)
	{
		request.position = us;
		auto result = playback.render (request, stop, revision);
		require (result.message.empty (), request.video + " " + result.message);
		require (result.revision == request.revision, "Неверная версия кадра");
		if (!result.picture) return false;
		shown = std::move (result.picture);
		return true;
	}

	void check_time (int64_t us, bool variable, bool raw)
	{
		frame (us);
		const auto& movie = *playback.movie;
		const int64_t actual = av_rescale_q (movie.current->pts, movie.video->time_base, millis);
		// Inverse of the test clip's known presentation schedule, independent of FFmpeg's seek.
		int64_t tick = std::max<int64_t> (0, us / 100000);
		int64_t index = std::min<int64_t> (89, variable && tick > 40 ? 40 + (tick - 40) / 2 : tick);
		const int64_t expected = 100 * (variable && index > 40 ? 40 + 2 * (index - 40) : index);
		const std::string where = request.video + " " + std::to_string (us) + " мкс";
		require (actual == expected, where + ", ожидалось " + std::to_string (expected) + " мс, получено " + std::to_string (actual));
		require (shown && shown->width == 640 && shown->height == 360, where + ", неверный размер");
		const int red = (shown->pixels[0] >> 16) & 255;
		require (std::abs (red - 2 * index) <= (raw ? 0 : 5), where + ", неверный цвет кадра");
	}

	void check_text (int source, const std::string& path, bool styled, int offset)
	{
		request.revision = ++revision;
		request.source = source;
		request.external = path;
		request.offset = offset;
		const int64_t start = (100 + offset) * 1000;
		const int64_t end = (750 + offset) * 1000;
		for (int64_t us : {start - 1, start, end - 1, end, start + 1}) {
			frame (us);
			const std::string where = request.video + " " + path + " #" + std::to_string (source) + " " + std::to_string (us) + " мкс";
			const bool active = us >= start && us < end;
			require (shown && (shown->pixels != playback.base->pixels) == active, where + ", видимость субтитров");
			if (!active || !styled) continue;
			int yellow = 0;
			for (int y = 0; y < shown->height / 2; ++y) {
				for (int x = 0; x < shown->width; ++x) {
					const auto pixel = shown->pixels[y * shown->pitch + x];
					if (((pixel >> 16) & 255) > 220 && ((pixel >> 8) & 255) > 220 && (pixel & 255) < 40) ++yellow;
				}
			}
			require (yellow > 50, where + ", отсутствует жёлтый текст ASS в верхней половине кадра");
		}
	}
};

void check_seeks (const std::string& root)
{
	const int64_t times[] = {18000000, 0, 50000, 99999, 100000, 308500, 900000, 999999, 1000000,
	                         1500000, 0, 490000, 270000, 0, 18000000, 0, 7500000, 8100000, 200000,
	                         7200000, 8999999, 9000000, 0, 2400000, 2399999, 11999999};
	for (std::string name : {"raw.avi", "fixed.mp4", "variable.mkv"}) {
		const bool variable = name == "variable.mkv";
		Preview preview (root + name);
		for (auto us : times) preview.check_time (us, variable, name == "raw.avi");
		std::mt19937 rng (42);
		for (int i = 0; i < 128; ++i) preview.check_time (rng () % 15000000, variable, name == "raw.avi");
		preview.check_time (-1, variable, name == "raw.avi");
		for (int i = 0; i < 128; ++i) {
			require (!preview.frame (0), "Повтор кадра на паузе не должен требовать перерисовки");
		}
		preview.request.width = 320;
		require (preview.frame (0) && preview.shown->width == 320 && preview.shown->height == 180, "Масштабирование на паузе");
		std::cout << name << " — переходы, пауза и масштабирование прошли\n";
	}
}

void check_history (const std::string& root)
{
	for (std::string name : {"raw.avi", "fixed.mp4", "variable.mkv"}) {
		const bool variable = name == "variable.mkv";
		// Cross the nominal GOP boundary in MP4 and the frame-rate change in MKV.
		const int anchor = variable ? 42 : 26;
		Preview preview (root + name);
		auto visit = [&] (int index) {
			const int tick = variable && index > 40 ? 40 + 2 * (index - 40) : index;
			preview.check_time (tick * 100000, variable, name == "raw.avi");
		};
		std::vector<std::shared_ptr<Picture>> pictures;
		for (int index = anchor - 4; index <= anchor; ++index) {
			visit (index);
			pictures.push_back (preview.shown);
		}
		const auto& movie = *preview.playback.movie;
		const auto seeks = movie.seek_count;
		for (int back : {1, 2, 3, 4, 3, 2, 1, 0, 4, 0}) {
			visit (anchor - back);
			const auto where = name + ", кадр " + std::to_string (anchor - back);
			require (movie.seek_count == seeks, where + ", лишний seek внутри окна");
			require (preview.shown->pixels == pictures[4 - back]->pixels, where + ", неверное изображение из окна");
		}
		visit (anchor + 1);
		require (movie.seek_count == seeks, name + ", лишний seek при продолжении вперёд");
		visit (anchor - 4); // Now five frames back, so the oldest frame must have been evicted.
		require (movie.seek_count > seeks, name + ", нет повторного декодирования вне окна");
		require (preview.shown->pixels == pictures.front ()->pixels, name + ", неверный кадр после повторного декодирования");
		visit (85);
		auto near_end = preview.shown;
		visit (89);
		auto last = preview.shown;
		const auto at_end = movie.seek_count;
		visit (85);
		require (preview.shown->pixels == near_end->pixels, name + ", неверный возврат из EOF");
		preview.check_time (25000000, variable, name == "raw.avi");
		require (preview.shown->pixels == last->pixels, name + ", неверный кадр после EOF");
		visit (88);
		require (movie.seek_count == at_end, name + ", лишний seek в конце потока");
	}
	std::cout << "Четыре предыдущих кадра, возврат вперёд и переход за границу окна прошли\n";
}

void check_held_frame (const std::string& root)
{
	Preview preview (root + "held.mkv");
	require (preview.frame (0), "Нет первого кадра VFR");
	const auto& movie = *preview.playback.movie;
	const auto seeks = movie.seek_count;
	const auto first = preview.playback.base;
	require (movie.origin > 0 && movie.current->pts == movie.origin, "Ожидалось ненулевое начало VFR");
	require (!preview.frame (3099999) && !preview.frame (0), "Повторная отрисовка внутри длинного кадра VFR");
	require (movie.seek_count == seeks, "Лишний seek при переходе внутри длинного кадра VFR");
	require (preview.frame (3100000) && preview.frame (0), "Переход между первыми кадрами VFR");
	require (movie.seek_count == seeks, "Повторный seek на границе между двумя готовыми кадрами");
	const auto still = preview.playback.base;

	// Both ASS boundaries fall inside one frame, 1.90 to 2.55 s after stream start.
	std::ifstream script (root + "text.ass", std::ios::binary);
	preview.request.project = std::make_shared<const std::string> (std::istreambuf_iterator<char> (script), std::istreambuf_iterator<char> ());
	preview.check_text (Project, "", true, 1800);
	require (preview.frame (3099999) && preview.shown->pixels == first->pixels, "Не исчез текст на неподвижном кадре VFR");
	require (preview.playback.base == still && movie.current->pts == movie.origin, "При обновлении текста изменился кадр VFR");
	require (preview.frame (3100000), "Не отрисован следующий кадр VFR");
	require (movie.current->pts == movie.origin + av_rescale_q (3100000, micros, movie.video->time_base), "Неверная граница кадра VFR");
	require (preview.frame (3099999) && movie.current->pts == movie.origin, "Не удалось вернуться на длинный кадр VFR");
	require (movie.seek_count == seeks, "Лишний seek при обновлении текста или возврате к кадру VFR");
	std::cout << "Длинный кадр VFR, ненулевое начало и обновление текста прошли\n";
}

void check_captions (const std::string& root)
{
	Preview preview (root + "tracks.mkv");
	preview.frame (0);
	require (preview.playback.movie->subtitles.size () == 2, "Ожидались две дорожки MKV");
	preview.check_text (Embedded, "", true, 0);
	preview.check_text (Embedded + 1, "", false, 0);
	preview.check_text (External, root + "text.ass", true, 0);
	preview.check_text (External, root + "utf16.srt", false, 0);
	std::ifstream script (root + "text.ass", std::ios::binary);
	preview.request.project = std::make_shared<const std::string> (std::istreambuf_iterator<char> (script), std::istreambuf_iterator<char> ());
	preview.check_text (Project, "", true, 0);
	preview.request.project = std::make_shared<const std::string> ("1\n00:00:00,100 --> 00:00:00,750\nПервая строка\nВторая строка\n");
	preview.check_text (Project, "", false, 125);
	preview.check_text (Project, "", false, -50);
	preview.check_text (Project, "", false, -100);
	preview.request.project.reset ();
	preview.request.source = NoCaptions;
	preview.request.revision = ++preview.revision;
	require (preview.frame (500000) && preview.shown == preview.playback.base, "Остались реплики предыдущего проекта");
	preview.request.video = root + "tracks.mp4";
	preview.check_text (Embedded, "", false, 0);
	require (preview.playback.movie->subtitles.size () == 1, "Ожидалась одна дорожка MP4");
	++preview.revision;
	// A cancelled job must not even try to reopen the previous session's file.
	preview.request.video = root + "removed.mp4";
	require (!preview.playback.render (preview.request, preview.stop, preview.revision).picture, "Выдан устаревший результат");
	preview.request.revision = preview.revision;
	preview.stop = true;
	require (!preview.playback.render (preview.request, preview.stop, preview.revision).picture, "Выдан кадр после остановки");
	std::cout << "ASS, SRT, mov_text, смена источника и отмена прошли\n";
}

void check_inputs (const std::string& root)
{
	for (const std::string& path : {root + "list.m3u8", root + "list.ffconcat", root + "missing.mp4", std::string ("raw.avi")}) {
		try {
			Preview invalid (path);
			invalid.frame (0);
		} catch (const Error&) {
			continue;
		}
		throw Error ("Неподдерживаемый источник принят " + path);
	}
	std::cout << "Неподдерживаемые источники отклонены\n";
}

} // namespace

int main (int argc, char** argv)
{
	if (argc != 2) return 2;
	try {
		const std::string root = std::string (argv[1]) + "/";
		check_seeks (root);
		check_history (root);
		check_held_frame (root);
		check_captions (root);
		check_inputs (root);
	} catch (const std::exception& e) {
		std::cerr << "Ошибка проверки видеомонитора. " << e.what () << '\n';
		return 1;
	}
	return 0;
}
