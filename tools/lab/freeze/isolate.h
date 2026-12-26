// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <fcntl.h>
#include <linux/landlock.h>
#include <stdexcept>
#include <string>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>

/* Ardour's headless post-engine "cache only" refresh still opens every
 * system LADSPA module. Restrict the worker *before* initializing Ardour.
 * No global namespace changes, no inheritance by the Python launcher. */
static void
isolate (std::string const& home, std::string const& bundles)
{
	auto fail = [] { throw std::runtime_error ("Worker requires Linux Landlock ABI >= 3"); };
	if (syscall (SYS_landlock_create_ruleset, nullptr, 0, LANDLOCK_CREATE_RULESET_VERSION) < 3) {
		fail ();
	}
	constexpr uint64_t read = LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR;
	constexpr uint64_t local = read | LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE |
	                           LANDLOCK_ACCESS_FS_REMOVE_DIR | LANDLOCK_ACCESS_FS_REMOVE_FILE |
	                           LANDLOCK_ACCESS_FS_MAKE_REG | LANDLOCK_ACCESS_FS_MAKE_DIR | LANDLOCK_ACCESS_FS_REFER;
	landlock_ruleset_attr rules {};
	rules.handled_access_fs = local | LANDLOCK_ACCESS_FS_EXECUTE | LANDLOCK_ACCESS_FS_MAKE_SYM |
	                         LANDLOCK_ACCESS_FS_MAKE_SOCK | LANDLOCK_ACCESS_FS_MAKE_FIFO |
	                         LANDLOCK_ACCESS_FS_MAKE_BLOCK | LANDLOCK_ACCESS_FS_MAKE_CHAR;
	int const fd = syscall (SYS_landlock_create_ruleset, &rules, sizeof (rules), 0);
	if (fd < 0) {
		fail ();
	}
	auto allow = [&] (std::string const& path, uint64_t access) {
		landlock_path_beneath_attr rule {};
		rule.allowed_access = access;
		rule.parent_fd = open (path.c_str (), O_PATH | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
		if (rule.parent_fd < 0 || syscall (SYS_landlock_add_rule, fd, LANDLOCK_RULE_PATH_BENEATH, &rule, 0)) {
			fail ();
		}
		close (rule.parent_fd);
	};
	allow (home, local);
	allow (bundles, read);
	if (prctl (PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || syscall (SYS_landlock_restrict_self, fd, 0)) {
		fail ();
	}
	close (fd);
}
