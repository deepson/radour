// SPDX-License-Identifier: GPL-3.0-or-later
// Two separately built, inert test executables. No Wine or plugin calls.
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static const char* value(const char* key) {
    const char* v = getenv(key);
    return v ? v : "-";
}

int main(int argc, char** argv) {
    int version = argc == 2 && !strcmp(argv[1], "--version");
    if (!version && (argc != 6 || strcmp(argv[2], "VST2"))) return 2;
    int fd = open("/tmp/reports", O_WRONLY);
    char line[2048];
    int n = snprintf(line, sizeof line, "%s\t%s\t%d\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n",
                     LABEL, version ? "version" : "host", getppid(), value("WINEPREFIX"),
                     value("WINELOADER"), value("WINESERVER"), value("WINEDLLPATH"),
                     value("WINEDLLOVERRIDES"), value("PATH"), version ? "-" : argv[3],
                     version ? "-" : argv[5]);
    if (n <= 0 || (size_t)n >= sizeof line || write(fd, line, n) != n) return 3;
    if (version) {
        puts("wine-" LABEL);
        return 0;
    }
    for (;;) pause();
}
