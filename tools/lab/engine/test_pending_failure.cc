// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK and Dummy fixtures only. Fail publication after the real temporary file
// has been written. No changes to the engine or libardour file operations.
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <jack/jack.h>
#include <unistd.h>
#ifdef TEST_ORPHANS
#include "../experiments/orphan_registry.h"
#endif

extern "C" int
rename (const char* from, const char* to) noexcept
{
    static auto const next = reinterpret_cast<decltype (&rename)> (dlsym (RTLD_NEXT, "rename"));
#ifdef TEST_ORPHANS
    // save_state has already released source and playlist read locks. Only
    // observe the publication explicitly requested by the private driver.
    if (!std::strcmp (from, "/test/Base/Base.tmp") &&
        (!std::strcmp (to, "/test/Base/Base.pending") || !std::strcmp (to, "/test/Base/Base.ardour")) &&
        !::access ("/test/capture-commit-test", F_OK) &&
        !::unlink ("/test/observe-orphans")) {
        try {
            auto engine = ARDOUR::AudioEngine::instance ();
            if (engine && engine->session ()) Orphans::observe (*engine->session (), "/test/orphan-state.json");
        } catch (...) {
            // The driver requires a complete observation. Keep rename noexcept.
        }
    }
#endif
    if (!std::strcmp (from, "/test/Base/Base.tmp") &&
        !std::strcmp (to, "/test/Base/Base.pending") &&
        !::access ("/test/capture-commit-test", F_OK) &&
        !::unlink ("/test/reject-pending")) {
        errno = ENOSPC;
        return -1;
    }
    return next (from, to);
}

// The linked JACK backend may itself be local to a dlopen group. Resolve
// the already-loaded client, never open a new backend or change its search path.
static decltype (&jack_disconnect)
real_disconnect ()
{
    auto fn = dlsym (RTLD_NEXT, "jack_disconnect");
    if (!fn) {
        auto handle = dlopen ("libjack.so.0", RTLD_NOW | RTLD_NOLOAD);
        if (handle) fn = dlsym (handle, "jack_disconnect");
    }
    if (!fn) _exit (125);
    return reinterpret_cast<decltype (&jack_disconnect)> (fn);
}

static bool
matches (const char* path, const char* src, const char* dst)
{
    char port[1024] = {};
    auto fd = open (path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return false;
    auto n = read (fd, port, sizeof (port));
    close (fd);
    return n > 0 && n < ssize_t (sizeof (port)) && (!std::strcmp (src, port) || !std::strcmp (dst, port));
}

extern "C" int
jack_disconnect (jack_client_t* client, const char* src, const char* dst)
{
    static auto const next = real_disconnect ();
    constexpr auto fail = "/test/reject-disconnect";
    constexpr auto retry = "/test/await-disconnect";
    if (::access ("/test/capture-commit-test", F_OK)) return next (client, src, dst);
    if (matches ("/test/reject-all-disconnects", src, dst)) {
        auto fd = open ("/test/disconnect-attempts", O_WRONLY | O_APPEND | O_CREAT | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (fd < 0 || write (fd, "x", 1) != 1 || close (fd)) _exit (124);
        errno = EIO;
        return -1;
    }
    if (matches (fail, src, dst) && !::rename (fail, retry)) {
        errno = EIO;
        return -1;
    }
    int const result = next (client, src, dst);
    if (!result && matches (retry, src, dst)) ::unlink (retry);
    return result;
}
