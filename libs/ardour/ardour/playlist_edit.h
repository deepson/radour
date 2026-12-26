/* SPDX-License-Identifier: GPL-2.0-or-later */
#pragma once

#include <atomic>

namespace ARDOUR {

/* Multiple publishers, one process-thread consumer. Even an already set
 * flag needs a release RMW: the acquire taking the last publication must
 * also see changes made by earlier publishers on other threads. */
class PlaylistEditFlag
{
public:
	void publish () { _pending.exchange (true, std::memory_order_release); }
	bool pending () const { return _pending.load (std::memory_order_relaxed); }
	bool take () { return pending () && _pending.exchange (false, std::memory_order_acquire); }

private:
	static_assert (ATOMIC_BOOL_LOCK_FREE == 2, "Playlist notifications must be lock-free");
	std::atomic<bool> _pending {false};
};

} // namespace ARDOUR
