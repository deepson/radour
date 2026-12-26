/* DAW Lab. SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <memory>
#include <sigc++/trackable.h>

namespace RegionEvent {

/* GUI thread only. Each region has several canvas items forwarding events
 * to the same editor. One sigc::mem_fun per item puts all those slots on
 * the editor's linear trackable list. Removing them one by one on a large
 * playlist then costs quadratic time. Share a single invalidation callback.
 * Items still own their signals. The link never owns the editor or view. */
template <class Target>
class TargetLink final
{
public:
	explicit TargetLink (Target& target) : _target (&target), _trackable (&target)
	{
		_trackable->add_destroy_notify_callback (this, &invalidate);
	}

	~TargetLink ()
	{
		if (_target) {
			_trackable->remove_destroy_notify_callback (this);
		}
	}

	TargetLink (const TargetLink&) = delete;
	TargetLink& operator= (const TargetLink&) = delete;

	Target* get () const { return _target; }

private:
	static void* invalidate (void* data)
	{
		static_cast<TargetLink*> (data)->_target = nullptr;
		return nullptr;
	}

	Target* _target;
	/* Resolve the virtual base while Target is alive. Another notification
	 * may release our last slot during the trackable base destructor. */
	sigc::trackable* const _trackable;
};

template <class Target>
std::shared_ptr<TargetLink<Target>>
link (Target& target)
{
	// PublicEditor is normally a singleton. Check identity and liveness as
	// a replacement editor can even occupy the same address.
	static std::weak_ptr<TargetLink<Target>> last;
	auto shared = last.lock ();
	if (!shared || shared->get () != &target) {
		shared = std::make_shared<TargetLink<Target>> (target);
		last = shared;
	}
	return shared;
}

template <class Target, class Event, class... Params, class... Args>
auto bind (Target& target, bool (Target::*method) (Event*, Params...), Args... args)
{
	return [receiver = RegionEvent::link (target), method, args...] (Event* event) {
		auto* editor = receiver->get ();
		return editor && (editor->*method) (event, args...);
	};
}

} // namespace RegionEvent
