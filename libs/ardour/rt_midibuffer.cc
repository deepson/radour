/*
 * Copyright (C) 2019 Paul Davis <paul@linuxaudiosystems.com>
 *
 * This program is free software; you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation; either version 2 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License along
 * with this program; if not, write to the Free Software Foundation, Inc.,
 * 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA.
 */

#include <iostream>
#include <algorithm>    // std::reverse

#include "pbd/malign.h"
#include "pbd/compose.h"
#include "pbd/error.h"
#include "pbd/debug.h"

#include "temporal/beats.h"

#include "ardour/debug.h"
#include "ardour/midi_buffer.h"
#include "ardour/midi_state_tracker.h"
#include "ardour/rt_midibuffer.h"

using namespace std;
using namespace ARDOUR;
using namespace PBD;

template<class TimeType, class DistanceType>
RTMidiBufferBase<TimeType,DistanceType>::RTMidiBufferBase ()
	: _size (0)
	, _capacity (0)
	, _data (0)
	, _reversed (false)
	, _pool_size (0)
	, _pool_capacity (0)
	, _pool (0)
{
}

template<class TimeType, class DistanceType>
RTMidiBufferBase<TimeType,DistanceType>::~RTMidiBufferBase()
{
	cache_aligned_free (_data);
	cache_aligned_free (_pool);
}

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::resize (size_t size)
{
	if (_data && size < _capacity) {

		if (_size < size) {
			/* truncate */
			_size = size;
		}

		return;
	}

	Item* old_data = _data;

	cache_aligned_malloc ((void**) &_data, size * sizeof (Item));

	if (_size) {
		assert (old_data);
		memcpy ((void*) _data, (void*) old_data, _size * sizeof (Item));
		cache_aligned_free (old_data);
	}

	_capacity = size;
}

template<class TimeType, class DistanceType>
bool
RTMidiBufferBase<TimeType,DistanceType>::reversed () const
{
	return _reversed;
}

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::reverse ()
{
	if (_size == 0) {
		return;
	}

	Item* previous_note_on[16][128];
	uint8_t note_num;
	uint8_t channel;
	int32_t i;

	memset (previous_note_on, 0, sizeof (Item*) * 16 * 128);

	if (_reversed) {
		i = _size - 1;
	} else {
		i = 0;
	}

	/* iterate from start to end, or end-to-start, depending on current
	 * _reversed status. Find each note on, and swap it with the relevant
	 * note off.
	 */

	while ((_reversed && (i >= 0)) || (!_reversed && (i < (int32_t) _size))) {

		Item* item = &_data[i];

		if (!item->bytes[0]) {
			/* event is 3 bytes or less, so regular MIDI data */
			switch (item->bytes[1] & 0xf0) { /* status byte */
			case MIDI_CMD_NOTE_ON:
				note_num = item->bytes[2];
				channel = item->bytes[1] & 0xf;
				if (!previous_note_on[channel][note_num]) {
					previous_note_on[channel][note_num] = item;
				} else {
					std::cerr << "error: note is already on! ... ignored\n";
				}
				break;
			case MIDI_CMD_NOTE_OFF: /* note off */
				note_num = item->bytes[2];
				channel = item->bytes[1] & 0xf;
				if (previous_note_on[channel][note_num]) {
					swap (item->bytes[1], previous_note_on[channel][note_num]->bytes[1]);
					previous_note_on[channel][note_num] = 0;
				} else {
					std::cerr << "discovered note off without preceding note on... ignored\n";
				}
				break;
			default:
				break;
			}
		}

		if (_reversed) {
			--i;
		} else {
			++i;
		}
	}

	_reversed = !_reversed;
}

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::dump (uint32_t cnt)
{
	cerr << this << " total items: " << _size << " within " << _capacity << " blob pool: " << _pool_capacity << " used " << _pool_size << endl;

	for (uint32_t i = 0; i < _size && i < cnt; ++i) {

		Item* item = &_data[i];
		uint32_t size;
		uint8_t const* addr = bytes (*item, size);

		cerr << i << " @ " << item->timestamp << " sz=" << size << '\t';

		cerr << hex;
		for (size_t j =0 ; j < size; ++j) {
			cerr << "0x" << hex << (int)addr[j] << dec << '/' << (int)addr[j] << ' ';
		}
		cerr << dec << endl;
	}
}

template<class TimeType, class DistanceType>
uint32_t
RTMidiBufferBase<TimeType,DistanceType>::write (TimeType time, Evoral::EventType /*type*/, uint32_t size, const uint8_t* buf)
{
	/* This buffer stores only MIDI, we don't care about the value of "type" */

	if (!buf || !size) {
		return 0;
	}
	if (_size >= _capacity) {
		resize (_capacity + 1024);
	}

	_data[_size].timestamp = time;

	/* Even a 3-byte SysEx needs its length. Inline entries use
	 * midi_event_size(status), which only covers fixed sizes.
	 */
	if (size > 3 || buf[0] == MIDI_CMD_COMMON_SYSEX) {
		uint32_t off = store_blob (size, buf);
		if (off == UINT32_MAX) {
			return 0;
		}

		/* Offsets are 4-byte aligned. Use bit zero as the tag and put
		 * it in bytes[0] on either byte order, without losing bit 7.
		 */
		_data[_size].offset = GUINT32_TO_LE (off | 1u);

	} else {

		assert ((int) size == Evoral::midi_event_size (buf[0]));

		/* A zero first byte marks an inline fixed-size message. */
		_data[_size].bytes[0] = 0;

		switch (size) {
		case 3:
			_data[_size].bytes[3] = buf[2];
			/* fallthru */
		case 2:
			_data[_size].bytes[2] = buf[1];
			/* fallthru */
		case 1:
			_data[_size].bytes[1] = buf[0];
			break;
		}
	}

	++_size;

	return size;
}

/* requires C++20 to be usable */
/*
static
bool
item_timestamp_earlier (ARDOUR::template<class TimeType, class DistanceType>
RTMidiBufferBase<TimeType,DistanceType>::Item const & item, samplepos_t const & time)
{
	return item.timestamp < time;
}
*/

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::track (MidiStateTracker& mst, TimeType start, TimeType end)
{
	PBD::RWLock::ReaderLock lm (_lock, PBD::RWLock::TryLock);

	if (!lm.locked()) {
		return;
	}

	bool reverse;
	Item foo;
	Item* iend;
	Item* item;
	foo.timestamp = start;

	if (start < end) {
		iend = _data+_size;
		item = lower_bound (_data, iend, foo, [](Item const & a, Item const & b) { return a.timestamp < b.timestamp; });
		reverse = false;
	} else {
		iend = _data;
		--iend; /* yes, this is technically "illegal" but we will never indirect */
		Item* uend = _data + _size;
		item = upper_bound (_data, uend, foo, [](Item const & a, Item const & b) { return a.timestamp < b.timestamp; });

		if (item == uend) {
			--item;
		}

		reverse = true;
	}

	while ((item != iend) && ((reverse && (item->timestamp > end)) || (!reverse && (item->timestamp < end)))) {

		TimeType evtime = item->timestamp;

		/* Adjust event times to be relative to 'start', taking
		 * 'offset' into account.
		 */

		if (reverse) {
			if (evtime > start) {
				--item;
				continue;
			}
		} else {
			if (evtime < start) {
				++item;
				continue;
			}
		}

		uint32_t size;
		mst.track (bytes (*item, size));

		if (reverse) {
			--item;
		} else {
			++item;
		}
	}
}

template<class TimeType, class DistanceType>
uint32_t
RTMidiBufferBase<TimeType,DistanceType>::read (MidiBuffer& dst, TimeType start, TimeType  end, MidiNoteTracker& tracker, DistanceType offset)
{
	PBD::RWLock::ReaderLock lm (_lock, PBD::RWLock::TryLock);

	if (!lm.locked()) {
		return 0;
	}

	bool reverse;
	Item foo;
	Item* iend;
	Item* item;
	foo.timestamp = start;
	uint32_t count = 0;

	if (start < end) {
		iend = _data+_size;
		item = lower_bound (_data, iend, foo, [](Item const & a, Item const & b) { return a.timestamp < b.timestamp; });
		reverse = false;
	} else {
		iend = _data;
		--iend; /* yes, this is technically "illegal" but we will never indirect */
		Item* uend = _data + _size;
		item = upper_bound (_data, uend, foo, [](Item const & a, Item const & b) { return a.timestamp < b.timestamp; });

		if (item == uend) {
			--item;
		}

		reverse = true;
	}

#ifndef NDEBUG
	TimeType unadjusted_time;
	Item* last = &_data[_size-1];
#endif

	DEBUG_TRACE (DEBUG::MidiRingBuffer, string_compose ("read from %1 .. %2 .. initial index = %3 (time = %4) (range in list of  %7 %5..%6)\n", start, end, item - _data, item->timestamp, _data->timestamp, last->timestamp, _size));
	// dump (999);

	while ((item != iend) && ((reverse && (item->timestamp > end)) || (!reverse && (item->timestamp < end)))) {

		TimeType evtime = item->timestamp;

#ifndef NDEBUG
		unadjusted_time = evtime;
#endif
		/* Adjust event times to be relative to 'start', taking
		 * 'offset' into account.
		 */

		if (reverse) {
			if (evtime > start) {
				--item;
				continue;
			}
			evtime = start - evtime;
		} else {
			if (evtime < start) {
				++item;
				continue;
			}
			evtime -= start;
		}

		evtime += offset;

		uint32_t size;
		uint8_t const* addr = bytes (*item, size);

		const samplepos_t evsamples (timepos_t (evtime).samples());

		if (!dst.push_back (evsamples, Evoral::MIDI_EVENT, size, addr)) {
			DEBUG_TRACE (DEBUG::MidiRingBuffer, string_compose ("MidiRingBuffer: overflow in destination MIDI buffer, stopped after %1 events, dst size = %2\n", count, dst.size()));
			break;
		}

		DEBUG_TRACE (DEBUG::MidiRingBuffer, string_compose ("read event sz %1 @ %2 (=> %3 via -%4 +%5\n", size, unadjusted_time, evtime, start, offset));

#if 0
		cerr << "\tevent @ " << unadjusted_time << " evtime " << evtime << " off " << offset << " sz=" << size << '\t';
		cerr << "\t0x" << hex << (int)addr[0] << dec << ' ';
		for (size_t j = 1 ; j < size; ++j) {
			cerr << "0x" << hex << (int)addr[j] << dec << '/' << (int)addr[j] << ' ';
		}
		cerr << '\n';
#endif

		tracker.track (addr);

		if (reverse) {
			--item;
		} else {
			++item;
		}
		++count;
	}

	DEBUG_TRACE (DEBUG::MidiRingBuffer, string_compose ("total events found for %1 .. %2 = %3\n", start, end, count));
	return count;
}

template<class TimeType, class DistanceType>
uint32_t
RTMidiBufferBase<TimeType,DistanceType>::alloc_blob (uint32_t size)
{
	/* Sizes and offsets are bytes, including the length prefix. Keep
	 * every header aligned, including after an odd-length SysEx.
	 */
	uint64_t const required = uint64_t (_pool_size) + sizeof (Blob) + size;
	if (required > UINT32_MAX - 3) {
		return UINT32_MAX;
	}
	uint32_t const end = (uint32_t (required) + 3u) & ~3u;
	if (end > _pool_capacity) {
		uint8_t* fresh = nullptr;
		uint32_t const capacity = std::min<uint64_t> (UINT32_MAX, std::max<uint64_t> (end, 256 + 2 * uint64_t (_pool_capacity)));
		if (cache_aligned_malloc ((void**) &fresh, capacity) != 0 || !fresh) {
			return UINT32_MAX;
		}
		if (_pool_size) {
			memcpy (fresh, _pool, _pool_size);
		}
		cache_aligned_free (_pool);
		_pool = fresh;
		_pool_capacity = capacity;
	}

	uint32_t const offset = _pool_size;
	_pool_size = end;

	return offset;
}

template<class TimeType, class DistanceType>
uint32_t
RTMidiBufferBase<TimeType,DistanceType>::store_blob (uint32_t size, uint8_t const * data)
{
	uint32_t offset = alloc_blob (size);
	if (offset == UINT32_MAX) {
		return offset;
	}
	uint8_t* addr = &_pool[offset];

	*(reinterpret_cast<uint32_t*> (addr)) = size;
	addr += sizeof (size);
	memcpy (addr, data, size);

	return offset;
}

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::clear ()
{
	/* mark main array as empty */
	_size = 0;
	/* free the entire current pool size, if any */
	_pool_size = 0;
	/* rendering new data .. it will not be reversed */
	_reversed = false;
}

template<class TimeType, class DistanceType>
DistanceType
RTMidiBufferBase<TimeType,DistanceType>::span() const
{
	if (_size == 0 || _size == 1) {
		return DistanceType ();
	}

	const Item* last = &_data[_size-1];
	const Item* first = &_data[0];

	return last->timestamp - first->timestamp;
}

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::track_state (TimeType when, MidiStateTracker& mst) const
{
	uint32_t evsize;

	for (uint32_t index = 0; index < _size; ++index) {
		if (_data[index].timestamp >= when) {
			break;
		}
		mst.track (bytes (_data[index], evsize));
	}
}

template<class TimeType, class DistanceType>
void
RTMidiBufferBase<TimeType,DistanceType>::convert (RTMidiBufferBase<Temporal::Beats,Temporal::Beats>& beats)
{
	/* Convert timestamps, taking advantage of the fact that beats and
	 * samples are both 64 bit integers, and thus Item::timestamp is the
	 * same size and type for both.
	 */

	for (uint32_t n = 0; n < _size; ++n) {
		auto item = &_data[n];
		Temporal::Beats b = timepos_t (item->timestamp).beats ();
		item->timestamp = b.to_ticks ();
	}

	/* Hand over all the data */

	beats._data = reinterpret_cast<RTMidiBufferBase<Temporal::Beats,Temporal::Beats>::Item*> (_data);
	beats._size = _size;
	beats._capacity = _capacity;
	beats._reversed = _reversed;
	beats._pool = _pool;
	beats._pool_size = _pool_size;
	beats._pool_capacity = _pool_capacity;

	_data = nullptr;
	_capacity = 0;
	_pool = nullptr;
	_size = 0;
	_pool_size = 0;
	_pool_capacity = 0;
}



// Explicit instantiation
namespace ARDOUR {
template class RTMidiBufferBase<samplepos_t,samplecnt_t>;
template class RTMidiBufferBase<Temporal::Beats,Temporal::Beats>;
}
