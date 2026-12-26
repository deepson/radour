/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "dub_cues.h"

#include <cassert>
#include <fstream>
#include <iterator>

int
main (int argc, char** argv)
{
	assert (argc == 2);
	std::ifstream input (argv[1], std::ios::binary);
	assert (input);
	std::string data ((std::istreambuf_iterator<char> (input)), std::istreambuf_iterator<char> ());

	std::vector<Dubbing::Cue> rows;
	std::vector<size_t>       indices;
	std::string               message;

	/* Same synthetic file and expectations as reader.rs. */
	assert (Dubbing::parse (data, rows, message));
	assert (message.find ("9") != std::string::npos);
	assert (rows.size () == 3);
	assert (rows[0].actor == "Анна" && rows[0].text == "В пять, если успею.");
	assert (rows[0].start_ms == 1500 && rows[0].end_ms == 3500);
	assert (rows[1].actor == "Пётр" && rows[1].text == "Всем\u00a0добрый вечер!");
	assert (rows[1].start_ms == 1500 && rows[1].end_ms == 5300);
	assert (rows[2].actor == "Лев" && rows[2].text == "Во сколько,\nты сказал?");
	assert (rows[2].start_ms == 2070 && rows[2].end_ms == 4150);

	assert (Dubbing::filter ("(?i)^(пётр|лев)$", rows, indices, message));
	assert (message.empty ());
	assert (indices.size () == 2 && indices[0] == 1 && indices[1] == 2);
	assert (!Dubbing::filter ("(", rows, indices, message));
	assert (!message.empty () && indices.size () == 2);
	assert (!Dubbing::parse ("", rows, message));
	assert (!message.empty () && rows.size () == 3);
	assert (Dubbing::filter ("", rows, indices, message));
	assert (message.empty () && indices.size () == 3);

	assert (Dubbing::parse ("00:00:00,000 --> 00:00:00,001\n<i>Да.</i>", rows, message));
	assert (message.empty () && rows.size () == 1);
	assert (rows[0].actor.empty () && rows[0].text == "Да.");
	assert (Dubbing::filter ("X", rows, indices, message));
	assert (indices.empty ());
	assert (Dubbing::filter ("", {}, indices, message));
	assert (indices.empty ());
	return 0;
}
