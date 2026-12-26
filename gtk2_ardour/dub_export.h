/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <cerrno>
#include <cstdio>
#include <fcntl.h>
#include <filesystem>
#include <functional>
#include <glib.h>
#include <glib/gstdio.h>
#ifdef _WIN32
#include <io.h>
#else
#include <unistd.h>
#endif

#include "dub_cuebook.h"

namespace Dubbing {
namespace Export {

namespace fs = std::filesystem;
enum class Format { CSV, SRT };

inline bool
available (const CueBook& book, bool pending, bool ready, bool recording)
{
	return ready && !pending && !recording && !book.pending () && !book.ids ().empty ();
}

/* Inspect before asking for confirmation. Recheck the same destination
 * both after the user's answer and immediately before publication. */
struct Destination {
	std::string path;
	Format format = Format::CSV;
	bool exists = false;
	GStatBuf info {};
	fs::file_time_type modified {};
};

inline std::string
inspect (const std::string& path, const std::string& source, Destination& out)
{
	std::error_code ec;
	const auto file = fs::u8path (path);
	const auto ext = file.extension ().u8string ();
	const bool srt = !g_ascii_strcasecmp (ext.c_str (), ".srt");
	if (!file.is_absolute () || path.find ('\0') != std::string::npos ||
	    (!srt && g_ascii_strcasecmp (ext.c_str (), ".csv"))) {
		return "Выберите локальный файл с расширением .csv или .srt.";
	}
	auto parent = fs::canonical (file.parent_path (), ec);
	if (ec || !fs::is_directory (parent, ec)) {
		return "Каталог экспорта недоступен.";
	}
	const auto target = parent / file.filename ();
	Destination dest;
	dest.path = target.u8string ();
	dest.format = srt ? Format::SRT : Format::CSV;
	const auto status = fs::symlink_status (target, ec);
	if (status.type () != fs::file_type::not_found) {
		if (ec || !fs::is_regular_file (status) || g_stat (dest.path.c_str (), &dest.info) ||
		    fs::hard_link_count (target, ec) != 1 || ec) {
			return "Нужен обычный файл без ссылок.";
		}
		dest.modified = fs::last_write_time (target, ec);
		if (ec) {
			return "Не удалось проверить файл назначения.";
		}
		dest.exists = true;
	}
	/* A transferred session may have a missing original. Even then,
	 * reserve the original name. Resolve parent aliases and source links. */
	if (!source.empty ()) {
		auto original = fs::absolute (fs::u8path (source), ec);
		if (ec) {
			return "Не удалось проверить путь исходных субтитров.";
		}
		/* weakly_canonical alone leaves a dangling final link unresolved. */
		for (unsigned depth = 0; fs::is_symlink (original, ec); ++depth) {
			const auto link = fs::read_symlink (original, ec);
			if (depth >= 40 || ec) {
				return "Не удалось проверить ссылку на субтитры.";
			}
			original = original.parent_path () / link;
		}
		original = fs::weakly_canonical (original, ec);
		if (ec || original == target || (dest.exists && fs::equivalent (original, target, ec))) {
			return "Нельзя заменить исходные субтитры. Выберите другое имя.";
		}
	}
	out = dest;
	return {};
}

inline bool
unchanged (const Destination& dest, const std::string& source)
{
	Destination now;
	return inspect (dest.path, source, now).empty () && now.path == dest.path && now.format == dest.format &&
	       now.exists == dest.exists && (!dest.exists ||
	       (now.info.st_dev == dest.info.st_dev && now.info.st_ino == dest.info.st_ino &&
	        now.info.st_size == dest.info.st_size && now.modified == dest.modified));
}

inline std::string
timestamp (int64_t ms, char separator)
{
	char text[48];
	std::snprintf (text, sizeof text, "%02lld:%02d:%02d%c%03d", static_cast<long long> (ms / 3600000),
	               int (ms / 60000 % 60), int (ms / 1000 % 60), separator, int (ms % 1000));
	return text;
}

/* Quoting alone does not stop spreadsheet formulas. Guard the first
 * significant character even after invisible Unicode spacing or controls. */
inline std::string
field (const std::string& value)
{
	std::string out = "\"";
	for (auto p = value.c_str (); *p; p = g_utf8_next_char (p)) {
		const auto c = g_utf8_get_char (p);
		if (c == '=' || c == '+' || c == '-' || c == '@' || c == '\t' || c == '\r' || c == '\n' ||
		    c == 0xff1d || c == 0xff0b || c == 0xff0d || c == 0xff20) {
			out += '\'';
			break;
		}
		if (!g_unichar_isspace (c) && !g_unichar_iscntrl (c) && g_unichar_type (c) != G_UNICODE_FORMAT) {
			break;
		}
	}
	for (char c : value) {
		if (c == '"') {
			out += '"';
		}
		out += c;
	}
	return out + '"';
}

/* The model already contains plain text. Escape literal markup and
 * timing arrows. A completely empty SRT line would end the cue early. */
inline std::string
srt_text (const std::string& text)
{
	std::string out;
	size_t start = 0;
	for (;;) {
		const size_t end = text.find_first_of ("\r\n", start);
		const auto line = text.substr (start, end - start);
		bool blank = true;
		for (auto p = line.c_str (); *p && blank; p = g_utf8_next_char (p)) {
			blank = g_unichar_isspace (g_utf8_get_char (p));
		}
		if (blank) {
			out += "<i></i>";
		}
		for (char c : line) {
			switch (c) {
			case '&': out += "&amp;"; break;
			case '{': out += "&#123;"; break;
			case '<': out += "&lt;"; break;
			case '>': out += "&gt;"; break;
			default: out += c;
			}
		}
		out += "\r\n";
		if (end == std::string::npos) {
			return out;
		}
		start = end + 1;
		if (text[end] == '\r' && text[start] == '\n') {
			++start;
		}
	}
}

struct Temporary {
	std::string path;
	std::FILE* stream = nullptr;

	Temporary () = default;
	Temporary (const Temporary&) = delete;
	Temporary& operator= (const Temporary&) = delete;

	~Temporary ()
	{
		if (stream) {
			std::fclose (stream);
		}
		if (!path.empty ()) {
			g_unlink (path.c_str ());
		}
	}

	bool open (const fs::path& target)
	{
		auto name = (target.parent_path () / ".cuebook-XXXXXX").u8string ();
#ifdef O_CLOEXEC
		const int fd = g_mkstemp_full (&name[0], O_RDWR | O_CLOEXEC, 0600);
#else
		const int fd = g_mkstemp (&name[0]);
#endif
		if (fd < 0) {
			return false;
		}
		path.swap (name);
		stream = fdopen (fd, "wb");
		if (!stream) {
			g_close (fd, nullptr);
		}
		return stream != nullptr;
	}

	bool put (const std::string& data)
	{
		return std::fwrite (data.data (), 1, data.size (), stream) == data.size ();
	}

	bool finish ()
	{
		if (std::fflush (stream) || std::ferror (stream)) {
			return false;
		}
#ifdef _WIN32
		if (_commit (_fileno (stream))) {
#else
		if (fsync (fileno (stream))) {
#endif
			return false;
		}
		const int rc = std::fclose (stream);
		stream = nullptr;
		return !rc;
	}
};

struct Result {
	size_t count;
	std::string error;
};

inline Result
save (const Destination& dest, bool confirmed, const std::string& source, const std::vector<Cue>& rows,
      const std::vector<size_t>& ids, int64_t offset, int64_t preroll, const std::function<bool ()>& allowed)
{
	if (ids.empty () || !allowed ()) {
		return {0, "Экспорт недоступен. Проверьте выборку и остановите запись."};
	}
	if (dest.exists && !confirmed) {
		return {0, "Замена файла требует подтверждения."};
	}
	if (!unchanged (dest, source)) {
		return {0, "Файл назначения изменился. Выберите его заново."};
	}
	const bool srt = dest.format == Format::SRT;
	const auto target = fs::u8path (dest.path);
	Temporary tmp;
	if (!tmp.open (target)) {
		return {0, "Не удалось создать временный файл рядом с выбранным файлом."};
	}
	const Result failed {0, "Не удалось записать файл. Проверьте права и свободное место."};
	if (!srt && !tmp.put ("\xef\xbb\xbf№,№ в проекте,Курсор,Начало,Конец,Роль,Реплика\r\n")) {
		return failed;
	}
	size_t count = 0;
	for (size_t n = 0; n < ids.size (); ++n) {
		const size_t i = ids[n];
		if (i >= rows.size () || (n && ids[n - 1] >= i)) {
			return {0, "Устаревшая выборка реплик."};
		}
		if (n % 256 == 0 && !allowed ()) {
			return {0, "Экспорт прерван."};
		}
		const auto& cue = rows[i];
		if (cue.start_ms < 0 || cue.end_ms <= cue.start_ms || preroll < 0 ||
		    (offset > 0 && cue.end_ms > INT64_MAX - offset)) {
			return {0, "Недопустимый интервал реплики."};
		}
		const auto time = span (cue, offset, preroll);
		if (!time.end) {
			continue;
		}
		++count;
		if (srt) {
			if (time.end >= 36000000000LL) {
				return {0, "После сдвига время превышает предел SRT в 9999 часов."};
			}
			const auto text = srt_text (cue.text);
			if (text.size () > 256 * 1024) {
				return {0, "После экранирования реплика слишком длинна для повторного импорта SRT."};
			}
			if (!tmp.put (std::to_string (count) + "\r\n" + timestamp (time.start, ',') + " --> " +
			              timestamp (time.end, ',') + "\r\n" + text + "\r\n")) {
				return failed;
			}
		} else if (!tmp.put (std::to_string (count) + "," + std::to_string (i + 1) + "," +
		                     timestamp (time.locate, '.') + "," + timestamp (time.start, '.') + "," +
		                     timestamp (time.end, '.') + "," + field (cue.actor) + "," + field (cue.text) + "\r\n")) {
			return failed;
		}
	}
	if (!count) {
		return {0, "После сдвига нет реплик для экспорта."};
	}
	if (!tmp.finish ()) {
		return failed;
	}
	if (!unchanged (dest, source) || !allowed ()) {
		return {0, "Экспорт отменён. Изменился файл, выборка или состояние записи."};
	}
	/* Publish only complete files. A new destination must never replace
	 * a concurrent creation, even between the last check and publication. */
	std::error_code ec;
	if (dest.exists) {
		fs::rename (fs::u8path (tmp.path), target, ec);
		if (!ec) {
			tmp.path.clear ();
		}
	} else {
#if defined(__linux__) && defined(RENAME_NOREPLACE)
		if (renameat2 (AT_FDCWD, tmp.path.c_str (), AT_FDCWD, dest.path.c_str (), RENAME_NOREPLACE) == 0) {
			tmp.path.clear ();
			return {count, {}};
		}
		if (errno != ENOSYS && errno != EINVAL && errno != EOPNOTSUPP) {
			return failed;
		}
#endif
		fs::create_hard_link (fs::u8path (tmp.path), target, ec);
	}
	return ec ? failed : Result {count, {}};
}

} // namespace Export
} // namespace Dubbing
