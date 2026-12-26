// SPDX-License-Identifier: GPL-2.0-or-later
#pragma once

#include <algorithm>
#include <cstddef>

namespace ARDOUR {

/* Visit audio connections by their unique registration number. BackendPort
 * validates the data type when connecting and keeps the set stable during
 * processing. Bound stack space even for sessions with hundreds of inputs. */
template<typename Port, typename Connections, typename Mix, typename Id>
void dummy_mix_order (Connections const& connections, Mix mix, Id id)
{
	auto earlier = [&] (Port const* a, Port const* b) { return id (a) < id (b); };
	Port* last = nullptr;
	constexpr std::size_t width = 64;
	std::size_t remaining = connections.size ();
	while (remaining) {
		Port* batch[width];
		std::size_t count = 0;
		for (auto const& p : connections) {
			auto port = static_cast<Port*> (p.get ());
			if (last && !earlier (last, port)) {
				continue;
			}
			if (count < width) {
				batch[count++] = port;
				if (count == width && remaining > count) {
					std::make_heap (batch, batch + count, earlier);
				}
			} else if (earlier (port, batch[0])) {
				std::pop_heap (batch, batch + count, earlier);
				batch[count - 1] = port;
				std::push_heap (batch, batch + count, earlier);
			}
		}
		if (count == 0) {
			return;
		}
		if (remaining > width) {
			std::sort_heap (batch, batch + count, earlier);
		} else if (!std::is_sorted (batch, batch + count, earlier)) {
			std::sort (batch, batch + count, earlier);
		}
		for (std::size_t i = 0; i < count; ++i) {
			mix (batch[i]);
		}
		last = batch[count - 1];
		remaining -= count;
	}
}

} // namespace ARDOUR
