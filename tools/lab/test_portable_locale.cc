// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone Linux test. All catalogs and process environment changes are synthetic.
#include "ardour/lab_locale.h"

#include <cassert>
#include <clocale>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <glib.h>
#include <libintl.h>

#ifdef NDEBUG
#error Run the locale test with assertions enabled
#endif

namespace fs = std::filesystem;

static void
catalog (const fs::path& dir, const std::string& domain)
{
	// A native-endian GNU MO with UTF-8 metadata and a single translation.
	const char source[] = "Voice";
	const char target[] = "Голос";
	const char meta[] = "Content-Type: text/plain; charset=UTF-8\n";
	constexpr uint32_t data = 15 * sizeof (uint32_t);
	constexpr uint32_t translation = data + sizeof (source);
	const uint32_t words[] = { 0x950412de, 0, 2, 28, 44, 0, 0,
	                           0, translation - 1, sizeof (source) - 1, data,
	                           sizeof (meta) - 1, translation, sizeof (target) - 1, translation + sizeof (meta) };
	const auto messages = dir / "ru/LC_MESSAGES";
	fs::create_directories (messages);
	std::ofstream out (messages / (domain + ".mo"), std::ios::binary);
	out.write (reinterpret_cast<const char*> (words), sizeof (words));
	out.write (source, sizeof (source));
	out.write (meta, sizeof (meta));
	out.write (target, sizeof (target));
	out.close ();
	assert (out);
}

static void
translate (const char* domain, const std::string& dir)
{
	assert (bindtextdomain (domain, dir.c_str ()));
	assert (bind_textdomain_codeset (domain, "UTF-8"));
	assert (std::string (dgettext (domain, "Voice")) == "Голос");
}

int
main ()
{
	char* temp = g_dir_make_tmp ("dawlab-locale-XXXXXX", nullptr);
	assert (temp);
	const fs::path root (temp);
	g_free (temp);
	const auto fallback = root / "installed";
	const auto moved = root / "Студия 2/share/ardour9/locale";
	catalog (fallback, "lab-installed");
	catalog (root / "original/share/ardour9/locale", "lab-moved");
	fs::rename (root / "original", root / "Студия 2");
	const auto file = moved / "ru/LC_MESSAGES/lab-moved.mo";
	assert (g_setenv ("LC_ALL", "ru_RU.UTF-8", true));
	assert (g_setenv ("LANGUAGE", "ru", true));
	assert (std::setlocale (LC_ALL, "C"));
	auto directory = [&] { return DAWLab::init_cli_locale (fallback.c_str ()); };
	g_unsetenv ("DAWLAB_LOCALEDIR");
	assert (directory () == fallback);
	for (auto bad : { fs::path (""), fs::path ("."), fs::path ("share/locale"), root / "missing", file }) {
		assert (g_setenv ("DAWLAB_LOCALEDIR", bad.c_str (), true));
		assert (directory () == fallback);
	}
	assert (std::string (std::setlocale (LC_MESSAGES, nullptr)) == "C");
	assert (g_setenv ("DAWLAB_LOCALEDIR", moved.c_str (), true));
	auto selected = directory ();
	g_unsetenv ("DAWLAB_LOCALEDIR");
#if defined(__linux__) && ENABLE_NLS
	assert (selected == moved);
	translate ("lab-moved", selected);
	assert (g_setenv ("LC_ALL", "C", true));
	assert (g_setenv ("DAWLAB_LOCALEDIR", moved.c_str (), true));
	assert (directory () == moved);
	assert (std::string (dgettext ("lab-moved", "Voice")) == "Voice");
	g_unsetenv ("DAWLAB_LOCALEDIR");
#else
	assert (selected == fallback);
	assert (std::string (std::setlocale (LC_MESSAGES, nullptr)) == "C");
#endif
	assert (std::string (std::setlocale (LC_NUMERIC, nullptr)) == "C");
	assert (std::string (std::setlocale (LC_CTYPE, nullptr)) == "C");
	assert (std::setlocale (LC_MESSAGES, "ru_RU.UTF-8"));
	translate ("lab-installed", directory ());
	fs::remove_all (root);
}
