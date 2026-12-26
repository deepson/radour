// SPDX-License-Identifier: GPL-3.0-or-later
// Private probe only. This is called by the main context during effClose,
// never in the audio handler. No fallback file, no creation and no truncation.
#pragma once
#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

namespace lab_vst2 {
inline bool append_private(int directory, const char* text, size_t size) noexcept {
    const char* marker = std::getenv("LAB_PROBE");
    constexpr size_t prefix = sizeof("LAB_VST2_RT ") - 1;
    if (!marker || std::strcmp(marker, "sandbox") != 0 ||
        size <= prefix + 2 || size >= 4000 || std::memcmp(text, "LAB_VST2_RT ", prefix) ||
        text[prefix] != '{' || text[size - 2] != '}' || text[size - 1] != '\n')
        return false;
    const int fd = ::openat(directory, "lab-vst2-rt.jsonl",
                            O_WRONLY | O_APPEND | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) return false;
    struct stat st{};
    bool done = false;
    if (!::fstat(fd, &st) && S_ISREG(st.st_mode) && (st.st_mode & 07777) == 0600 &&
        st.st_uid == ::geteuid() && st.st_nlink == 1 && st.st_size < 1048576) {
        // A single O_APPEND write into the harness's private tmpfs keeps the
        // four independent hosts' records separate. Never append a partial tail.
        ssize_t result;
        do {
            result = ::write(fd, text + prefix, size - prefix);
        } while (result < 0 && errno == EINTR);
        done = result == static_cast<ssize_t>(size - prefix);
    }
    ::close(fd);
    return done;
}

inline void report_private(const char* text, size_t size) noexcept {
    const int dir = ::open("/tmp", O_RDONLY | O_DIRECTORY | O_CLOEXEC | O_NOFOLLOW);
    if (dir < 0) return;
    append_private(dir, text, size);
    ::close(dir);
}
} // namespace lab_vst2
