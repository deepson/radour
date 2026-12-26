// SPDX-License-Identifier: GPL-3.0-or-later
// Compare the installed timepos_t formatter with the original implementation.
#include <cstdint>
#include <iostream>
#include <locale>
#include <random>
#include <stdexcept>
#include <string>

#include "pbd/compose.h"
#include "temporal/timeline.h"

using Temporal::timepos_t;

namespace {

/* Exercise a host changing the global C++ locale without depending on any
 * particular system language pack or changing the machine's configuration. */
struct Grouped : std::numpunct<char> {
	char do_thousands_sep () const override { return '_'; }
	std::string do_grouping () const override { return "\3"; }
};

std::string
reference (bool beats, int64_t value)
{
	return beats ? string_compose ("b%1", value) : string_compose ("a%1", value);
}

void
check (bool beats, int64_t value, bool round_trip)
{
	const auto pos = beats ? timepos_t::from_ticks (value) : timepos_t::from_superclock (value);
	const auto expected = reference (beats, value);
	const auto actual = pos.str ();
	if (actual != expected) {
		throw std::runtime_error ("expected '" + expected + "', got '" + actual + "'");
	}

	/* operator== considers a0 and b0 equal. Start in the opposite domain
	 * and check both the domain and the exact signed integer explicitly. */
	if (round_trip) {
		auto parsed = timepos_t::zero (!beats);
		if (!parsed.string_to (actual) || parsed.is_beats () != beats || parsed.val () != value) {
			throw std::runtime_error ("timepos_t did not round-trip '" + actual + "'");
		}
	}
}

size_t
exercise (bool classic)
{
	size_t count = 0;
	auto both = [&] (int64_t value) {
		check (false, value, classic);
		check (true, value, classic);
		count += 2;
	};
	both (0);
	both (int62_t::min);
	both (int62_t::min + 1);
	both (int62_t::max - 1);
	both (int62_t::max);
	both (timepos_t::max (Temporal::BeatTime).val ());
	for (int64_t power = 1;; power *= 10) {
		for (int delta : {-1, 0, 1}) {
			both (power + delta);
			both (-power - delta);
		}
		if (power > int62_t::max / 10) {
			break;
		}
	}
	std::mt19937_64 random (0xDA4098);
	std::uniform_int_distribution<int64_t> values (int62_t::min, int62_t::max);
	for (size_t i = 0; i < 65536; ++i) {
		both (values (random));
	}
	return count;
}

} // namespace

int
main ()
{
	const auto previous = std::locale::global (std::locale::classic ());
	const auto plain = exercise (true);
	std::locale::global (std::locale (std::locale::classic (), new Grouped));
	if (reference (true, -1234567) != "b-1_234_567") {
		throw std::runtime_error ("test locale did not enable numeric grouping");
	}
	const auto grouped = exercise (false);
	std::locale::global (std::locale::classic ());
	check (true, -1234567, true);
	check (false, 1234567, true);
	std::locale::global (previous);
	std::cout << "PASS  timepos_t, " << plain + 2 << " classic round trips, "
	          << grouped << " grouped comparisons, both time domains\n";
}
