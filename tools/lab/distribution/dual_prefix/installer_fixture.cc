// SPDX-License-Identifier: GPL-3.0-or-later
// Compile the original argument builder without any GTK, spawn or event loop code.
#define DAWLAB_INSTALLER_TEST
#define main unused_self_test
#include "lab_installer.cc"
#undef main
#include <cstdio>
#include <fstream>

static void emit(const std::string& value) {
    std::fwrite(value.data(), 1, value.size(), stdout);
    std::putchar(0);
}

int main(int argc, char** argv) {
    namespace fs = std::filesystem;
    using namespace DAWLab;
    const auto role = fs::path(argv[0]).filename();
    if (role == "wine" || role == "wine64") {
        if (argc == 3 && std::string(argv[1]) == "wineboot.exe" && std::string(argv[2]) == "-i") {
            // The real preparer sets cwd to its new private .dawlab directory.
            const auto dir = fs::current_path();
            if (dir.filename() != ".dawlab" || !getenv("WINEPREFIX") ||
                dir.parent_path() != getenv("WINEPREFIX") || fs::exists("../system.reg")) return 21;
            fs::create_directories("../drive_c/windows/system32");
            fs::create_directory("../dosdevices");
            std::ofstream("../system.reg") << "WINE REGISTRY Version 2\n#arch=win64\n";
            return 0;
        }
        if (argc != 2) return 22;
        emit(argv[0]);
        emit(argv[1]);
        emit(fs::current_path().string());
        for (auto p = environ; *p; ++p) emit(*p);
        return fs::path(argv[1]).filename() == "Отказ.exe" ? 37 : 0;
    }
    if (role == "wineserver") return argc == 2 && std::string(argv[1]) == "-w" ? 0 : 23;
    if (role != "choices" || argc != 8) return 24;
    Paths paths {argv[3], argv[4], argv[5], false, false, argv[6]};
    if (*argv[7]) {
        if (!load_paths("Windows_VST", argv[7], paths)) return 25;
        paths.exe = argv[3];
    }
    struct stat selected {};
    if (!installer_file(paths.exe, selected) || !same_installer(paths.exe, selected)) return 26;
    auto args = std::string(argv[1]) == "check" ? compat_arguments(paths, argv[2])
                                               : arguments(paths, argv[2], std::string(argv[1]) == "accept");
    for (auto item : as_argv(args)) if (item) emit(item);
    return 0;
}
