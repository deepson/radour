/* SPDX-License-Identifier: GPL-3.0-or-later */
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* All sizes are byte counts except count, which is an element count.
 * Input buffers must be readable for the call. NULL is valid for size 0.
 * Output strings are UTF-8 views, not necessarily nul-terminated.
 */
typedef struct {
	const char* data;
	size_t      size;
} DawCueBytes;

typedef struct {
	int64_t     start_ms;
	int64_t     end_ms;
	DawCueBytes actor;
	DawCueBytes text;
} DawCueRow;

typedef struct {
	int              ok;
	DawCueBytes      message;
	size_t           count;
	const DawCueRow* cues;    /* parse only */
	const size_t*    indices; /* filter only */
} DawCueResult;

/* A result owns all its views. Release it exactly once with daw_cues_free.
 * NULL indicates an internal failure. An error result must also be freed.
 * These calls allocate and must not run on the audio thread.
 */
const DawCueResult* daw_cues_parse (DawCueBytes data);
const DawCueResult* daw_cues_filter (DawCueBytes pattern, const DawCueBytes* actors, size_t count);
void                daw_cues_free (const DawCueResult* result);

#ifdef __cplusplus
} /* extern "C" */

#include <memory>
#include <string>
#include <vector>

namespace Dubbing {

struct Cue {
	int64_t     start_ms;
	int64_t     end_ms;
	std::string actor;
	std::string text;
};

namespace Detail {

typedef std::unique_ptr<const DawCueResult, decltype (&daw_cues_free)> Result;

inline DawCueBytes
bytes (const std::string& value)
{
	return DawCueBytes {value.data (), value.size ()};
}

inline std::string
copy (DawCueBytes value)
{
	return value.size ? std::string (value.data, value.size) : std::string ();
}

inline bool
check (const Result& result, std::string& error)
{
	if (!result) {
		error = "Внутренняя ошибка обработки субтитров";
		return false;
	}
	error = copy (result->message);
	return result->ok != 0;
}

} /* namespace Detail */

/* Both functions leave the output vector untouched on failure.
 * Successful partial imports return true with a warning in error.
 */
inline bool
parse (const std::string& data, std::vector<Cue>& out, std::string& error)
{
	Detail::Result result (daw_cues_parse (Detail::bytes (data)), daw_cues_free);
	if (!Detail::check (result, error)) {
		return false;
	}
	std::vector<Cue> rows;
	rows.reserve (result->count);
	for (size_t i = 0; i < result->count; ++i) {
		const DawCueRow& row = result->cues[i];
		rows.push_back (Cue {row.start_ms, row.end_ms, Detail::copy (row.actor), Detail::copy (row.text)});
	}
	rows.swap (out);
	return true;
}

inline bool
filter (const std::string& pattern, const std::vector<Cue>& all, std::vector<size_t>& indices, std::string& error)
{
	if (all.size () > 100000) {
		error = "Слишком много реплик для фильтра";
		return false;
	}
	std::vector<DawCueBytes> actors;
	actors.reserve (all.size ());
	for (const Cue& cue : all) {
		actors.push_back (Detail::bytes (cue.actor));
	}
	Detail::Result result (daw_cues_filter (Detail::bytes (pattern), actors.data (), actors.size ()), daw_cues_free);
	if (!Detail::check (result, error)) {
		return false;
	}
	std::vector<size_t> matches;
	if (result->count) {
		matches.assign (result->indices, result->indices + result->count);
	}
	matches.swap (indices);
	return true;
}

} /* namespace Dubbing */
#endif
