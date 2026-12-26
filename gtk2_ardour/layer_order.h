/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <list>
#include <map>

namespace Editing {

/* Preserve the stream's region list order. Only the canvas stack changes. */
template <typename View>
void
raise_region_views (std::list<View*>& views)
{
	using Layer = decltype (views.front ()->region ()->layer ());
	std::map<Layer, std::list<View*>> layers;
	for (auto i = views.begin (); i != views.end ();) {
		auto const current = i++;
		auto* view = *current;
		if (!view->is_valid ()) {
			delete view;
			views.erase (current);
			continue;
		}

		/* Match the old insertion order, including ties. An equal highest
		 * layer was appended only if a lower layer had already appeared.
		 * All other ties were inserted before the first equal element. */
		auto const layer = view->region ()->layer ();
		auto& bucket = layers[layer];
		if (layers.size () > 1 && layer == layers.rbegin ()->first) {
			bucket.push_back (view);
		} else {
			bucket.push_front (view);
		}
	}

	for (auto const& layer : layers) {
		for (auto* view : layer.second) {
			/* Also raises ghosts, each under its current canvas parent. */
			view->visual_layer_on_top ();
		}
	}
}

} // namespace Editing
