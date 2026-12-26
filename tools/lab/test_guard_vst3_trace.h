/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

/* Test-only lifecycle markers, never called from audio processing. Record the
 * PID even when the external scanner captures its own stdout and stderr. */
static void trace_guard(const char* event)
{
    FILE* f = fopen("/test/events", "a");
    if (!f || fprintf(f, "%ld %s\n", (long)getpid(), event) < 0 || fclose(f)) abort();
}
