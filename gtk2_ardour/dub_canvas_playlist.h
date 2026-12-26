/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <functional>
#include <memory>
#include <glibmm/main.h>

#include "pbd/event_loop.h"
#include "pbd/signals.h"
#include "temporal/tempo.h"
#include "ardour/playlist.h"
#include "ardour/region.h"
#include "ardour/track.h"
#include "dub_canvas_takes.h"

namespace Dubbing {

/* One observer per enabled lane. Playlist notifications may arrive in
 * bursts and under a write lock. Defer the read until the next UI idle. */
class TakeWatch final : public sigc::trackable
{
public:
	using Display = std::function<void (const TakeIndex&)>;

	TakeWatch (const std::shared_ptr<ARDOUR::Track>& track, PBD::EventLoop* loop, Display display)
		: _track (track)
		, _loop (loop)
		, _display (std::move (display))
	{
		track->PlaylistChanged.connect (_connections, PBD::EventLoop::__invalidator (*this, __FILE__, __LINE__),
		                                [this] { queue (); }, _loop);
		Temporal::TempoMap::MapChanged.connect (_connections, PBD::EventLoop::__invalidator (*this, __FILE__, __LINE__),
		                                       [this] { queue (); }, _loop);
		queue ();
	}

	~TakeWatch () { _idle.disconnect (); }

	void queue ()
	{
		if (!_idle.connected ()) {
			_idle = Glib::signal_idle ().connect (sigc::mem_fun (*this, &TakeWatch::refresh));
		}
	}

private:
	bool refresh ()
	{
		auto track = _track.lock ();
		auto playlist = track ? track->playlist () : nullptr;
		if (playlist != _playlist.lock ()) {
			_contents.disconnect ();
			/* Retire queued notifications and their invalidator on every switch. */
			_playlist_lifetime.notify_callbacks ();
			_playlist = playlist;
			if (playlist) {
				auto ir = PBD::EventLoop::__invalidator (_playlist_lifetime, __FILE__, __LINE__);
				playlist->ContentsChanged.connect (_contents, ir, [this] { queue (); }, _loop);
			}
		}

		std::vector<TakeIndex::Range> bounds;
		if (playlist) {
			bounds.reserve (playlist->n_regions ());
			playlist->foreach_region ([&bounds] (std::shared_ptr<ARDOUR::Region> r) {
				auto const start = r->first_sample ();
				bounds.emplace_back (start, start + r->length_samples ());
			});
		}
		_display (TakeIndex (bounds));
		return false;
	}

	std::weak_ptr<ARDOUR::Track>    _track;
	std::weak_ptr<ARDOUR::Playlist> _playlist;
	PBD::EventLoop*                 _loop;
	Display                         _display;
	PBD::ScopedConnectionList       _connections;
	sigc::trackable                 _playlist_lifetime;
	PBD::ScopedConnection           _contents;
	sigc::connection                _idle;
};

} // namespace Dubbing
