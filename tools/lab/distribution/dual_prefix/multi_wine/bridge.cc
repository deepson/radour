// SPDX-License-Identifier: GPL-3.0-or-later
// Native probe for VST2 only. The private root contains no actual Wine binaries.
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
constexpr char probe[] = "/lab/probe";

// Test double local to this executable. Never execute the .exe marker.
// Leave the real bridge's version query and PATH resolution intact.
extern "C" int posix_spawnp(pid_t* pid, const char* file, const posix_spawn_file_actions_t* actions,
                            const posix_spawnattr_t* attr, char* const argv[], char* const env[]) {
    if (!strcmp(file, host) && !strcmp(argv[0], host))
        return posix_spawn(pid, "/lab/data/yabridge/mock-host", actions, attr, argv, env);
    if (!strcmp(file, "wine") && argv[1] && !strcmp(argv[1], "--version") && !argv[2]) {
        auto spawn = reinterpret_cast<decltype(&posix_spawnp)>(dlsym(RTLD_NEXT, "posix_spawnp"));
        if (spawn) return spawn(pid, file, actions, attr, argv, env);
    }
    return EPERM;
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
    auto entry = reinterpret_cast<void*(*)(decltype(&callback))>(dlsym(h, "VSTPluginMain"));
    if (!entry) std::_Exit(4);
    entry(callback);
    std::_Exit(5); // Mock receivers never answer bridge IPC.
}

static bool clean() {
    return !getenv("WINEPREFIX") && !getenv("WINELOADER") && !getenv("WINESERVER") &&
           getenv("PATH") && !strcmp(getenv("PATH"), "/lab/router");
}

int main(int argc, char** argv) {
    if (argc != 2 || strcmp(argv[0], probe) || !clean() || mkfifo("/tmp/reports", 0600)) return 2;
    auto stream = fdopen(open("/tmp/reports", O_RDWR), "r");
    if (!stream) return 2;
    const bool a = !strcmp(argv[1], "A") || !strcmp(argv[1], "AB");
    const bool b = !strcmp(argv[1], "B") || !strcmp(argv[1], "AB");
    if (!a && !b) return 2;
    printf("parent\t%d\n", getpid());
    std::thread first, second;
    if (a) first = std::thread(load, "/lab/left/Keys.so");
    if (b) second = std::thread(load, "/lab/right/Keys.so");
    for (int i = 0; i < 2 * (a + b); ++i) {
        char line[2048];
        if (!fgets(line, sizeof line, stream)) std::_Exit(6);
        fputs(line, stdout);
    }
    fflush(stdout);
    // The private PID namespace cleans up the waiting mock receivers.
    std::_Exit(clean() ? 0 : 10);
}
