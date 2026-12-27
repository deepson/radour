// SPDX-License-Identifier: GPL-3.0-or-later
// Private JACK fixture only. Fail publication after the real temporary file
// has been written. No changes to the engine or libardour file operations.
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <unistd.h>

extern "C" int
rename (const char* from, const char* to) noexcept
{
    static auto const next = reinterpret_cast<decltype (&rename)> (dlsym (RTLD_NEXT, "rename"));
    if (!std::strcmp (from, "/test/Base/Base.tmp") &&
        !std::strcmp (to, "/test/Base/Base.pending") &&
        !::access ("/test/capture-commit-test", F_OK) &&
        !::unlink ("/test/reject-pending")) {
        errno = ENOSPC;
        return -1;
    }
    return next (from, to);
}
