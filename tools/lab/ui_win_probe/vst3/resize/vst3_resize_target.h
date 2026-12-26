// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

namespace DAWLab {

// Socket and window allocations are in the same GTK coordinate space.
// Add all chrome once, including any border opposite the socket's origin.
inline bool
vst3_resize_target (int request, int socket, int window, int& target)
{
	if (request <= 0 || socket <= 0 || window < socket || window > 32767) {
		return false;
	}
	int const extra = window - socket;
	if (request > 32767 - extra) {
		return false;
	}
	target = request + extra;
	return true;
}

} // namespace DAWLab
