// SPDX-License-Identifier: GPL-3.0-or-later
// Run with python3 -B tools/lab/test_fade_event_cache.py.
#include "fade_event_cache.h"

#include <array>
#include <cfenv>
#include <cmath>
#include <cstdint>
#include <future>
#include <iostream>
#include <list>
#include <locale>
#include <string>
#include <thread>

#undef NDEBUG
#include <cassert>

namespace {
using ARDOUR::FadeEventCache;

struct Time {
	int64_t ticks = 0;
	bool beats = false;
	int64_t val () const { return ticks; }
	bool is_beats () const { return beats; }
};

struct Event {
	Time when;
	double value = 0;
};
using Events = std::list<Event*>;

// Each actual render returns a different string. A hit must return the old
// string without even invoking the callback.
struct Probe {
	unsigned calls = 0;
	std::string read (const Events& events) {
		auto* cache = FadeEventCache::current ();
		assert (cache);
		return cache->text (events, [this] { return std::to_string (++calls); });
	}
};

void test_key ()
{
	FadeEventCache active;
	Probe probe;
	Event a, b {{9007199254740992LL, false}, 0.5}, c {{9007199254741000LL, false}, 1.0};
	Events events {&a, &b, &c};
	assert (probe.read (events) == "1");
	Event copy = b;
	assert (probe.read ({&a, &copy, &c}) == "1" && probe.calls == 1);
	a.when.beats = true; // Audio and beat zero must have different keys.
	assert (probe.read (events) == "2");
	a.value = -0.0;
	assert (probe.read (events) == "3");
	++b.when.ticks; // A one-tick difference that a double would round away.
	assert (probe.read (events) == "4");
	c.value = std::nextafter (1.0, 0.0);
	assert (probe.read (events) == "5");
	events.reverse ();
	assert (probe.read (events) == "6");
	events.pop_back ();
	assert (probe.read (events) == "7");
	assert (probe.read (events) == "7" && probe.calls == 7);
}

void test_size_limit ()
{
	std::array<Event, 65> points {};
	Events events;
	for (size_t i = 0; i < 64; ++i) {
		points[i].when.ticks = i;
		points[i].value = i / 64.0;
		events.push_back (&points[i]);
	}
	FadeEventCache active;
	Probe probe;
	assert (probe.read (events) == "1");
	assert (probe.read (events) == "1" && probe.calls == 1);
	for (size_t i = 0; i < 64; ++i) {
		points[i].value = std::nextafter (points[i].value, 1.0);
		assert (probe.read (events) == std::to_string (i + 2));
	}
	points.back ().when.ticks = 64;
	events.push_back (&points.back ());
	assert (probe.read (events) == "66");
	assert (probe.read (events) == "67");
	events.pop_back ();
	assert (probe.read (events) == "65" && probe.calls == 67);
	assert (probe.read ({}) == "68");
	assert (probe.read ({}) == "69");
}

void test_capacity ()
{
	FadeEventCache active;
	Probe probe;
	Event event;
	auto read = [&] (int ticks) {
		event.when.ticks = ticks;
		return probe.read ({&event});
	};
	for (int pass = 0; pass < 2; ++pass) {
		for (int i = 1; i <= 4; ++i) {
			assert (read (i) == std::to_string (i));
		}
	}
	assert (probe.calls == 4 && read (1) == "1");
	assert (read (5) == "5");
	for (int i = 2; i <= 5; ++i) {
		assert (read (i) == std::to_string (i));
	}
	assert (read (1) == "6" && probe.calls == 6);
}

void test_failed_render ()
{
	FadeEventCache active;
	Probe probe;
	Event event;
	struct Failure {};
	try {
		active.text (Events {&event}, [] () -> std::string { throw Failure {}; });
		assert (false);
	} catch (const Failure&) {
	}
	// No partial entry can turn the retry into an empty hit.
	assert (probe.read ({&event}) == "1");
	assert (probe.read ({&event}) == "1" && probe.calls == 1);
}

void test_scope ()
{
	assert (!FadeEventCache::current ());
	FadeEventCache outer;
	assert (FadeEventCache::current () == &outer);
	Probe probe;
	Event event;
	assert (probe.read ({&event}) == "1");
	{
		FadeEventCache inner;
		assert (FadeEventCache::current () == &inner);
		assert (probe.read ({&event}) == "2");
		assert (probe.read ({&event}) == "2");
	}
	assert (FadeEventCache::current () == &outer);

	std::promise<void> ready, release;
	std::thread thread ([&] {
		assert (!FadeEventCache::current ());
		{
			FadeEventCache local;
			assert (FadeEventCache::current () == &local);
			Probe worker;
			assert (worker.read ({&event}) == "1" && worker.calls == 1);
			ready.set_value ();
			release.get_future ().wait ();
			assert (worker.read ({&event}) == "1" && worker.calls == 1);
		}
		assert (!FadeEventCache::current ());
	});
	ready.get_future ().wait ();
	assert (FadeEventCache::current () == &outer);
	assert (probe.read ({&event}) == "1" && probe.calls == 2);
	release.set_value ();
	thread.join ();
}

struct Comma : std::numpunct<char> {
	char do_decimal_point () const override { return ','; }
};

template <typename Change, typename Restore>
void test_format_bypass (Change change, Restore restore)
{
	FadeEventCache active;
	Probe probe;
	Event a, b {{1, false}, 0.25};
	assert (probe.read ({&a}) == "1");
	change ();
	assert (probe.read ({&a}) == "2"); // Do not read an existing entry.
	assert (probe.read ({&b}) == "3");
	assert (probe.read ({&b}) == "4");
	restore ();
	assert (probe.read ({&a}) == "1");
	assert (probe.read ({&b}) == "5"); // No insertion during bypass.
	assert (probe.read ({&b}) == "5" && probe.calls == 5);
}
} // namespace

int main ()
{
	test_scope ();
	assert (!FadeEventCache::current ());
	test_key ();
	test_size_limit ();
	test_capacity ();
	test_failed_render ();
	auto const locale = std::locale ();
	test_format_bypass ([&] { std::locale::global (std::locale (locale, new Comma)); },
	                    [&] { std::locale::global (locale); });
	for (int mode : {FE_DOWNWARD, FE_UPWARD, FE_TOWARDZERO}) {
		test_format_bypass ([mode] { assert (!std::fesetround (mode)); },
		                    [] { assert (!std::fesetround (FE_TONEAREST)); });
	}
	assert (!FadeEventCache::current ());
	std::cout << "PASS fade event cache keys, capacity, scope, threads and format bypass\n";
}
