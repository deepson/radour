// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone libsigc++ regression test. No display, session or audio engine.
#include <array>
#include <chrono>
#include <iostream>
#include <memory>
#include <optional>
#include <vector>
#include <sigc++/sigc++.h>
#include "region_event.h"

#undef NDEBUG
#include <cassert>

namespace {

struct Item;
struct View;
struct TestEvent {
	Item* item;
	View* view;
	bool  trim;
	bool  handled;
};

// Match ArdourCanvas::Item::EventAccumulator without pulling in GTK.
struct EventAccumulator {
	using result_type = bool;
	template <class Iterator>
	bool operator() (Iterator first, Iterator last) const
	{
		for (; first != last; ++first) {
			if (*first) {
				return true;
			}
		}
		return false;
	}
};

struct Item {
	sigc::signal1<bool, TestEvent*, EventAccumulator> Event;
};
struct Handle : Item {};
struct View {};
struct AudioView : View {
	std::array<Handle, 10> handles;
};

struct Editor : public virtual sigc::trackable {
	virtual ~Editor () = default;
	virtual bool handle (TestEvent*, Item*, View*, bool) = 0;
};

struct TestEditor final : Editor {
	unsigned calls = 0;
	std::unique_ptr<AudioView> disposable;
	std::unique_ptr<TestEditor>* owner = nullptr;

	bool handle (TestEvent* event, Item* item, View* view, bool trim) override
	{
		assert (event->item == item);
		assert (event->view == view);
		assert (event->trim == trim);
		++calls;
		if (disposable) {
			assert (view == disposable.get ());
			disposable.reset (); // Destroys the item whose Event is being emitted.
		}
		if (owner) {
			owner->reset (); // Do not access any members past this point.
		}
		return event->handled;
	}
};

void connect (Editor& editor, AudioView& view, size_t index)
{
	auto& item = view.handles[index];
	item.Event.connect (RegionEvent::bind (editor, &Editor::handle, &item, &view, index % 2 != 0));
}

bool emit (AudioView& view, size_t index, bool handled = true)
{
	auto& item = view.handles[index];
	TestEvent event {&item, &view, index % 2 != 0, handled};
	return item.Event (&event);
}

void test_dispatch_order ()
{
	TestEditor editor;
	unsigned crossings = 0, fallbacks = 0;
	bool intercept = false;
	AudioView view;
	auto& signal = view.handles[0].Event;
	// The frame handle's crossing handler normally lets the editor see
	// the same event. A handled event must stop further delivery.
	signal.connect ([&] (TestEvent*) { ++crossings; return intercept; });
	connect (editor, view, 0);
	signal.connect ([&] (TestEvent*) { ++fallbacks; return true; });
	assert (emit (view, 0));
	assert (crossings == 1 && editor.calls == 1 && fallbacks == 0);
	assert (emit (view, 0, false));
	assert (crossings == 2 && editor.calls == 2 && fallbacks == 1);
	intercept = true;
	assert (emit (view, 0));
	assert (crossings == 3 && editor.calls == 2 && fallbacks == 1);
	intercept = false;
	editor.notify_callbacks ();
	assert (emit (view, 0));
	assert (crossings == 4 && editor.calls == 2 && fallbacks == 2);
}

void test_lifetime ()
{
	AudioView view;
	std::optional<TestEditor> first (std::in_place);
	TestEditor second;
	connect (*first, view, 0);
	connect (second, view, 1);
	connect (*first, view, 2);
	assert (emit (view, 0));
	assert (!emit (view, 2, false));
	assert (emit (view, 1));
	assert (first->calls == 2 && second.calls == 1);

	auto const address = &*first;
	first.reset ();
	assert (!emit (view, 0));
	assert (emit (view, 1));
	first.emplace ();
	assert (&*first == address);
	connect (*first, view, 3);
	assert (!emit (view, 0));
	assert (!emit (view, 2));
	assert (emit (view, 3));
	assert (first->calls == 1 && second.calls == 2);

	first->notify_callbacks ();
	assert (!emit (view, 3));
	connect (*first, view, 4);
	assert (emit (view, 4));
	assert (!emit (view, 3));
	assert (emit (view, 1));
	assert (first->calls == 2 && second.calls == 3);
}

void test_delete_during_dispatch ()
{
	TestEditor editor;
	editor.disposable = std::make_unique<AudioView> ();
	connect (editor, *editor.disposable, 1);
	assert (emit (*editor.disposable, 1));
	assert (!editor.disposable && editor.calls == 1);

	AudioView view;
	auto receiver = std::make_unique<TestEditor> ();
	receiver->owner = &receiver;
	connect (*receiver, view, 0);
	assert (emit (view, 0));
	assert (!receiver && !emit (view, 0));
}

void test_drop_last_slot_during_notification (bool destroy_target)
{
	// Destruction callbacks may remove the final slot either before or after
	// libsigc++ has called the binding's own invalidation callback.
	for (bool first : {false, true}) {
		std::optional<TestEditor> editor (std::in_place);
		auto view = std::make_unique<AudioView> ();
		auto destroy = [] (void* data) -> void* {
			static_cast<std::unique_ptr<AudioView>*> (data)->reset ();
			return nullptr;
		};
		if (first) {
			editor->add_destroy_notify_callback (&view, destroy);
		}
		connect (*editor, *view, 0);
		if (!first) {
			editor->add_destroy_notify_callback (&view, destroy);
		}
		if (destroy_target) {
			editor.emplace (); // Destroys the current target before replacing it.
		} else {
			editor->notify_callbacks ();
		}
		assert (!view);
		AudioView next;
		connect (*editor, next, 0);
		assert (emit (next, 0) && editor->calls == 1);
	}
}

void test_close_track ()
{
	// All item slots disappear while their common editor is still alive.
	TestEditor editor;
	std::vector<AudioView> views (10000);
	for (auto& view : views) {
		for (size_t i = 0; i < view.handles.size (); ++i) {
			connect (editor, view, i);
			assert (emit (view, i));
		}
	}
	assert (editor.calls == 100000);
	auto const start = std::chrono::steady_clock::now ();
	views.clear ();
	auto const elapsed = std::chrono::steady_clock::now () - start;
	std::cout << "100000 region handlers released in "
	          << std::chrono::duration_cast<std::chrono::milliseconds> (elapsed).count () << " ms\n";
	AudioView next;
	connect (editor, next, 0);
	assert (emit (next, 0) && editor.calls == 100001);
}

} // namespace

int main ()
{
	test_dispatch_order ();
	test_lifetime ();
	test_delete_during_dispatch ();
	test_drop_last_slot_during_notification (false);
	test_drop_last_slot_during_notification (true);
	test_close_track ();
}
