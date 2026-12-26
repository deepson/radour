// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <cstddef>
#include <new>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <unistd.h>

// Single-threaded probe. GNU ld redirects these allocation calls in the
// executable. The client objects also undergo an undefined-symbol audit.
static bool measuring;
static unsigned allocations;

#define WATCH(symbol, args, pass) \
	extern "C" void* __real_##symbol args; \
	extern "C" void* __wrap_##symbol args { allocations += measuring; return __real_##symbol pass; }
WATCH (malloc, (size_t size), (size))
WATCH (calloc, (size_t n, size_t size), (n, size))
WATCH (realloc, (void* p, size_t size), (p, size))
WATCH (aligned_alloc, (size_t a, size_t size), (a, size))
WATCH (_Znwm, (size_t size), (size))
WATCH (_Znam, (size_t size), (size))
WATCH (_ZnwmSt11align_val_t, (size_t size, std::align_val_t a), (size, a))
WATCH (_ZnamSt11align_val_t, (size_t size, std::align_val_t a), (size, a))
#undef WATCH

static void
check_callback_filter (bool (*exercise_callbacks) ())
{
	for (bool control : {true, false}) {
		auto pid = fork ();
		CHECK (pid >= 0);
		if (!pid) {
			sock_filter code[] = {
				BPF_STMT (BPF_LD | BPF_W | BPF_ABS, offsetof (seccomp_data, nr)),
				BPF_JUMP (BPF_JMP | BPF_JEQ | BPF_K, SYS_exit_group, 0, 1),
				BPF_STMT (BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
				BPF_STMT (BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS)
			};
			sock_fprog filter {4, code};
			if (prctl (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) ||
			    prctl (PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &filter)) _exit (2);
			if (control) syscall (SYS_getpid); // must terminate with SIGSYS
			_exit (exercise_callbacks () ? 0 : 1);
		}
		int status;
		CHECK (waitpid (pid, &status, 0) == pid);
		if (control) {
			CHECK (WIFSIGNALED (status) && WTERMSIG (status) == SIGSYS);
		} else {
			CHECK (WIFEXITED (status) && WEXITSTATUS (status) == 0);
		}
	}
	std::fprintf (stderr, "PASS seccomp positive control and syscall-free callbacks\n");
}
