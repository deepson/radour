// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone probe of the exact private queue and scope headers applied to libardour.
#include "port_connection_batch.h"
#include "port_event_scope.h"
#include <cstdio>
#include <cstdlib>
#include <new>
#include <string>
#include <vector>

using namespace ARDOUR::PortEvents;
using ARDOUR::PortEventScope;

static size_t allocs, frees;

#ifndef SANITIZED
// Only this single-threaded probe replaces allocation. No hook in the DAW or Dummy.
void* operator new (size_t n) {
    if (void* mem = std::malloc (n ? n : 1)) { ++allocs; return mem; }
    throw std::bad_alloc ();
}
void operator delete (void* mem) noexcept {
    if (mem) ++frees;
    std::free (mem);
}
void operator delete (void* mem, size_t) noexcept { ::operator delete (mem); }
void* operator new[] (size_t n) { return ::operator new (n); }
void operator delete[] (void* p) noexcept { ::operator delete (p); }
void operator delete[] (void* p, size_t) noexcept { ::operator delete (p); }
#endif

static void check (bool ok, const char* message) {
    if (!ok) {
        std::fprintf (stderr, "probe: %s\n", message);
        std::exit (2);
    }
}

struct CountLess {
    static size_t calls;
    bool operator() (const Event& a, const Event& b) const noexcept {
        ++calls;
        return Less {} (a, b);
    }
};
size_t CountLess::calls = 0;
using Test = Batch<CountLess>;
using Queue = Test::Queue;

static void scale (size_t count, bool reverse, bool heap = false) {
    std::vector<std::string> names;
    for (size_t i = 0; i < count; ++i) {
        char name[16];
        std::snprintf (name, sizeof name, "In%05u", unsigned (reverse ? count - 1 - i : i));
        names.emplace_back (std::string (heap ? 96 : 0, 'x') + name);
    }
    const std::string source = heap ? std::string (96, 's') : "Out";
    Queue q;
    q.reserve (count * 3);
    CountLess::calls = 0;
    const auto start = allocs, released = frees;
    for (const auto& dest : names) Test::push (q, source, dest, true);
    const auto unique = CountLess::calls;
    size_t bits = 0;
    for (size_t n = count; n; n >>= 1) ++bits;
    check (unique <= count * (2 * bits + 2), "unique comparison ceiling");
    // All reverse pairs supersede their originals, including the tree owner.
    for (const auto& dest : names) Test::push (q, dest, source, false);
    for (const auto& dest : names) Test::push (q, source, dest, true);
    check (CountLess::calls <= 3 * count * (2 * bits + 2), "mixed comparison ceiling");
    const auto queued = allocs;
#ifndef SANITIZED
    check (queued - start == 3 * count * (heap ? 3 : 1), "unexpected node or index allocation");
#endif
    size_t visit = 0;
    Test::deliver (q, [&] (const Event& event) {
        const auto& dest = names[visit % count];
        const bool on = visit / count != 1;
        check (event.a == (on ? source : dest) && event.b == (on ? dest : source) &&
               event.connected == on && event.superseded == (visit < 2 * count), "FIFO or supersession");
        PortEventScope current (event.superseded);
        {
            PortEventScope nested (false);
            check (!PortEventScope::superseded (), "nested scope");
        }
        check (PortEventScope::superseded () == event.superseded, "restoring outer scope");
        ++visit;
    });
    check (q.empty () && visit == count * 3 && !PortEventScope::superseded (), "drain");
    check (queued == allocs && frees - released == queued - start, "drain allocations or retained nodes");
    std::printf ("SCALE %s %s n=%zu old_pair_visits=%zu unique_comparisons=%zu mixed_comparisons=%zu "
                 "delivered=%zu\n", reverse ? "desc" : "asc", heap ? "long" : "short", count, count * (count - 1) / 2,
                 unique, CountLess::calls, visit);
}

static void stop () {
    // Force vector growth, heap-backed strings, and replacement of the head key.
    const std::string a (128, 'a'), b (128, 'b');
    const auto start = allocs, released = frees;
    {
        Queue q;
        for (int pass = 0; pass < 4; ++pass) {
            for (int i = 0; i < 513; ++i) {
                Batch<>::push (q, a, b, true);
                Batch<>::push (q, b, a, false);
            }
            const auto before = allocs;
            Batch<>::discard (q);
            Batch<>::discard (q);
            check (q.empty () && before == allocs, "discard allocated");
        }
    }
    check (allocs - start == frees - released, "owned event or string survived stop");
#ifndef SANITIZED
    std::printf ("ALLOC index_extra=0 delivery=0 discard=0 stop_new=%zu stop_delete=%zu\n",
                 allocs - start, frees - released);
#endif
}

int main () {
    for (auto n : {1u, 1000u, 10000u}) {
        scale (n, false);
        scale (n, true);
    }
    scale (10000, false, true);
    stop ();
    std::puts ("PASS queue work bound, FIFO, scopes and disposal");
}
