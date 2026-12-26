// SPDX-License-Identifier: GPL-3.0-or-later
// Native host and fake Wine receiver for test_paths.py. No Wine or PE execution.
#include <cerrno>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <spawn.h>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>

constexpr char host[] = "/lab/data/yabridge/yabridge-host.exe";
constexpr char loader[] = "/lab/bin/mock-wine";
constexpr char reports[] = "/tmp/reports";

// Linked into this test executable only. Pass the original argv and envp to
// a fixed native receiver instead of the Wine launcher, ignoring PATH.
extern "C" int posix_spawnp(pid_t* pid, const char* file, const posix_spawn_file_actions_t* actions,
                            const posix_spawnattr_t* attr, char* const argv[], char* const env[]) {
    if (strcmp(file, host) || strcmp(argv[0], host)) return EPERM;
    return posix_spawn(pid, loader, actions, attr, argv, env);
}

static const char* value(const char* key) {
    auto p = getenv(key);
    return p ? p : "<unset>";
}

static int receive(char** argv) {
    int fd = open(reports, O_WRONLY);
    char line[1024];
    int n = snprintf(line, sizeof line, "child\t%d\t%d\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n",
                     getpid(), getppid(), argv[0], argv[1], argv[2], argv[3], argv[4],
                     value("WINELOADER"), value("WINESERVER"), value("WINEPREFIX"));
    // One atomic FIFO write. Stay alive until both requests have arrived.
    if (n <= 0 || size_t(n) >= sizeof line || write(fd, line, n) != n) return 7;
    for (;;) pause();
}

static intptr_t callback(void*, int opcode, int, intptr_t, void*, float) {
    return opcode == 1 ? 2400 : 0;
}

static void load(const char* path) {
    void* h = dlopen(path, RTLD_NOW | RTLD_LOCAL);
    if (!h) {
        fprintf(stderr, "%s\n", dlerror());
        std::_Exit(3);
    }
    if (strstr(path, ".vst3/")) {
        auto init = reinterpret_cast<bool(*)(void*)>(dlsym(h, "ModuleEntry"));
        auto factory = reinterpret_cast<void*(*)()>(dlsym(h, "GetPluginFactory"));
        if (!init || !factory || !init(h)) std::_Exit(4);
        factory();
    } else {
        auto entry = reinterpret_cast<void*(*)(decltype(&callback))>(dlsym(h, "VSTPluginMain"));
        if (!entry) std::_Exit(4);
        entry(callback);
    }
    std::_Exit(5); // No bridge should complete initialization.
}

int main(int argc, char** argv) {
    if (argc == 5 && !strcmp(argv[0], host)) return receive(argv);
    if (argc != 2 || strcmp(argv[0], "/lab/bin/probe")) return 2;
    const bool vst3 = !strcmp(argv[1], "vst3");
    if ((!vst3 && strcmp(argv[1], "vst2")) || mkfifo(reports, 0600)) return 2;
    auto stream = fdopen(open(reports, O_RDWR), "r");
    if (!stream) return 2;
    printf("parent\t%d\t%s\n", getpid(), value("WINEPREFIX"));
    std::thread a(load, vst3 ? "/lab/wrappers/GainA.vst3/Contents/x86_64-linux/GainA.so"
                             : "/lab/wrappers/GainA.so");
    std::thread b(load, vst3 ? "/lab/wrappers/GainB.vst3/Contents/x86_64-linux/GainB.so"
                             : "/lab/wrappers/GainB.so");
    char line[1024];
    for (int i = 0; i < 2; ++i) {
        if (!fgets(line, sizeof line, stream)) std::_Exit(6);
        fputs(line, stdout);
    }
    printf("parent\t%d\t%s\n", getpid(), value("WINEPREFIX"));
    fflush(stdout);
    // bwrap owns the private PID namespace and reaps the blocked test processes.
    std::_Exit(0);
}
