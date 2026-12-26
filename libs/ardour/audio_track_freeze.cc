// SPDX-License-Identifier: GPL-2.0-or-later
#include "ardour/audio_track_freeze.h"

#include <algorithm>
#include <cfenv>
#include <cmath>
#include <cstring>
#include <fstream>
#include <set>
#include <exception>

#include <glibmm/checksum.h>
#include <glibmm/fileutils.h>
#include <glibmm/miscutils.h>
#include <lilv/lilv.h>
#ifdef __SSE__
#include <xmmintrin.h>
#endif

#include "ardour/amp.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_track.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/disk_reader.h"
#include "ardour/filesystem_paths.h"
#include "ardour/gain_control.h"
#include "ardour/lv2_plugin.h"
#include "ardour/meter.h"
#include "ardour/phase_control.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/polarity_processor.h"
#include "ardour/session.h"
#include "ardour/sndfilesource.h"
#include "ardour/triggerbox.h"

using namespace ARDOUR;
using namespace Temporal;

namespace {

using Action  = AudioTrackFreeze::Action;
using Audio   = AudioTrackFreeze::Audio;
using Request = AudioTrackFreeze::Request;
using Status  = AudioTrackFreeze::Status;
using Poll    = std::function<void ()>;

struct Stop {
	Status      status;
	char const* reason;
};

void
require (bool ok, char const* reason)
{
	if (!ok) {
		throw Stop {Status::Refused, reason};
	}
}

/* Process-local only. Fixed width numbers, explicit lengths and counts.
 * Preserve floating point bits, including the sign of a zero sample. */
struct Digest {
	Glib::Checksum sum {Glib::Checksum::CHECKSUM_SHA256};

	void number (uint64_t n) {
		sum.update (reinterpret_cast<guchar const*> (&n), sizeof n);
	}

	void bytes (void const* p, size_t n) {
		number (n);
		sum.update (static_cast<guchar const*> (p), n);
	}

	void text (std::string const& s) { bytes (s.data (), s.size ()); }

	void real (double value) {
		require (std::isfinite (value), "Non-finite control value");
		bytes (&value, sizeof value);
	}

	void points (Evoral::ControlList const& list) {
		number (list.interpolation ());
		number (list.size ());
		for (auto const* event : list) {
			require (event->when.is_superclock (), "Musical-time automation");
			number (event->when.superclocks ());
			real (event->value);
		}
	}
};

std::string
checksum (Audio const& audio)
{
	Digest hash;
	for (auto const& channel : audio) {
		hash.bytes (channel.data (), channel.size () * sizeof (Sample));
	}
	return hash.sum.get_string ();
}

/* Only these bundled implementations have a known reset, plain control
 * inputs, no event outputs, no external resources and zero signal latency.
 * Do not assume a URI alone identifies the implementation. */
void
identify (LV2Plugin& plugin, Digest& hash)
{
	auto const uri = plugin.unique_id ();
	require (uri == "urn:ardour:a-eq" || uri == "urn:ardour:a-reverb" ||
	         uri == "urn:ardour:a-exp" || uri == "urn:ardour:a-exp#stereo" ||
	         uri == "urn:ardour:a-comp" || uri == "urn:ardour:a-comp#stereo",
	         "Unverified processor or external state");
	std::string const name = uri.substr (0, uri.find ('#'));
	std::string const bundle = name.substr (name.rfind (':') + 1) + ".lv2";
	auto const* lib = lilv_plugin_get_library_uri (static_cast<LilvPlugin const*> (plugin.c_plugin ()));
	require (lib && lilv_node_is_uri (lib), "Unknown plugin binary");
	std::unique_ptr<char, decltype (&lilv_free)> path (lilv_file_uri_parse (lilv_node_as_uri (lib), nullptr), lilv_free);
	require (path && Glib::file_test (path.get (), Glib::FILE_TEST_IS_REGULAR) &&
	         Glib::path_get_dirname (path.get ()) == Glib::build_filename (ardour_dll_directory (), "LV2", bundle),
	         "Not a bundled ACE plugin");
	std::ifstream file (path.get (), std::ios::binary);
	Glib::Checksum binary (Glib::Checksum::CHECKSUM_SHA256);
	char buffer[16384];
	require (file.peek () != std::ifstream::traits_type::eof (), "Missing or empty plugin binary");
	while (file.read (buffer, sizeof buffer) || file.gcount ()) {
		binary.update (reinterpret_cast<guchar const*> (buffer), file.gcount ());
	}
	require (file.eof () && !file.bad (), "Cannot fingerprint plugin binary");
	hash.text (uri);
	hash.text (binary.get_string ());
	hash.number (plugin.signal_tailtime ());
}

struct Port {
	uint32_t index;
	float value;
	std::shared_ptr<Evoral::ControlList> playback;
};

struct Stage {
	std::shared_ptr<LV2Plugin> original;
	std::shared_ptr<LV2Plugin> dsp;
	ChanMapping input;
	ChanMapping output;
	std::vector<Port> controls;
	std::vector<samplepos_t> splits;

	void run (BufferSet& buffers, samplepos_t start, samplepos_t end, uint64_t& calls) {
		auto next = std::upper_bound (splits.begin (), splits.end (), start);
		for (auto pos = start; pos < end;) {
			auto const until = next != splits.end () && *next < end ? *next++ : end;
			for (auto const& port : controls) {
				if (port.playback) {
					auto const value = port.playback->eval (timepos_t (pos));
					require (std::isfinite (value), "Invalid automation value");
					dsp->set_parameter (port.index, value, 0);
				}
			}
			++calls;
			if (dsp->connect_and_run (buffers, pos, until, 1., input, output, until - pos, pos - start)) {
				throw Stop {Status::Failed, "Plugin processing failed"};
			}
			pos = until;
		}
	}
};

void
capture_insert (PluginInsert& insert, ChanCount channels, Digest& hash, std::vector<Stage>& stages)
{
	require (insert.get_count () && insert.type () == LV2, "Unsupported processor");
	require (insert.configured () && insert.active () && !insert.has_sidechain () && !insert.custom_cfg () &&
	         insert.input_streams () == channels && insert.output_streams () == channels &&
	         insert.thru_map ().n_total () == 0 && !insert.plugin_latency (),
	         "Sidechain, bypass, latency or custom routing");
	hash.number (insert.inplace ());
	hash.number (insert.enabled ());
	hash.number (insert.get_count ());
	uint32_t channel = 0;
	for (uint32_t i = 0; i < insert.get_count (); ++i) {
		Stage stage;
		stage.original = std::dynamic_pointer_cast<LV2Plugin> (insert.plugin (i));
		require (stage.original && stage.original->get_info () && !stage.original->requires_fixed_sized_buffers () &&
		         !stage.original->signal_latency (), "Unsupported processor");
		auto& plugin = *stage.original;
		identify (plugin, hash);
		stage.input = insert.input_map (i);
		stage.output = insert.output_map (i);
		auto const width = insert.natural_output_streams ().n_audio ();
		require (width && stage.input.n_total () == width && stage.output.n_total () == width,
		         "Unexpected pins or connected detector");
		hash.number (width);
		for (uint32_t pin = 0; pin < width; ++pin, ++channel) {
			require (channel < channels.n_audio () && stage.input.get (DataType::AUDIO, pin) == channel &&
			         stage.output.get (DataType::AUDIO, pin) == channel, "Non-identity channel map");
			hash.number (channel);
		}

		hash.number (plugin.parameter_count ());
		for (uint32_t n = 0; n < plugin.parameter_count (); ++n) {
			if (!plugin.parameter_is_input (n) || !plugin.parameter_is_control (n)) {
				continue;
			}
			auto control = insert.automation_control (Evoral::Parameter (PluginAutomation, 0, n));
			require (control && control->alist () && !control->alist ()->frozen () &&
			         (control->automation_state () == Off || control->automation_state () == Play),
			         "Missing control or writable automation");
			Port port {n, plugin.get_parameter (n), {}};
			require (port.value >= control->lower () && port.value <= control->upper (), "Parameter out of range");
			std::string const symbol = plugin.port_symbol (n);
			require (symbol != "sidech" || (port.value == 0 && control->automation_state () == Off),
			         "Sidechain detector enabled or automated");
			hash.number (n);
			hash.text (symbol);
			hash.real (port.value);
			hash.number (control->automation_state ());
			if (control->automation_state () == Play) {
				auto list = control->alist ();
				require (!list->empty () && list->time_domain () == AudioTime &&
				         list->interpolation () != Evoral::ControlList::Curved, "Unsupported automation curve");
				port.playback = std::make_shared<Evoral::ControlList> (*list);
				hash.points (*port.playback);
				samplepos_t previous = -1;
				for (auto const* event : *port.playback) {
					auto const pos = event->when.samples ();
					require (pos > previous && timepos_t (pos) == event->when, "Ambiguous automation point");
					require (float (event->value) >= control->lower () && float (event->value) <= control->upper (),
					         "Automation out of range");
					previous = pos;
					stage.splits.push_back (pos);
				}
			}
			stage.controls.push_back (port);
		}
		std::sort (stage.splits.begin (), stage.splits.end ());
		stage.splits.erase (std::unique (stage.splits.begin (), stage.splits.end ()), stage.splits.end ());
		stages.push_back (std::move (stage));
	}
	require (channel == channels.n_audio (), "Incomplete output map");
}

struct Plan {
	ChanCount channels;
	std::vector<Stage> stages;
	std::vector<std::shared_ptr<AudioRegion>> clips;
	std::string state;
};

void
capture_route (AudioTrack& track, Request const& req, Poll const& poll, Plan& plan, Digest& hash)
{
	std::vector<std::shared_ptr<Processor>> route;
	track.foreach_processor ([&] (std::weak_ptr<Processor> const& p) { route.push_back (p.lock ()); });
	bool disk = false;
	size_t index = 0;
	for (auto const& p : route) {
		require (!!p, "Lost processor");
		if (!disk) {
			disk = !!std::dynamic_pointer_cast<DiskReader> (p);
			if (disk) {
				require (p->active () && p->output_streams () == plan.channels, "Inactive or mismatched disk reader");
				hash.text (p->id ().to_s ());
			}
			continue;
		}
		require (!p->does_routing () && !p->effective_latency () && !p->user_latency (),
		         "Routing tap or latency before endpoint");
		hash.text (p->id ().to_s ());
		hash.number (p->active ());
		/* Only identities at the reset boundary. Never skip a fader or
		 * silently end the render at an unrequested routing processor. */
		if (p == track.triggerbox ()) {
			require (track.triggerbox ()->empty (), "Active clip launcher");
		} else if (p == track.polarity ()) {
			require (track.phase_control ()->none () && track.phase_control ()->automation_state () == Off,
			         "Polarity or phase automation");
		} else if (p == track.trim ()) {
			auto trim = track.trim_control ();
			require (trim->get_value () == 1. && !trim->slaved () && trim->automation_state () == Off,
			         "Non-neutral trim");
		} else if (!std::dynamic_pointer_cast<PeakMeter> (p)) {
			auto insert = std::dynamic_pointer_cast<PluginInsert> (p);
			require (insert && insert->id () == req.prefix[index], "Selection is not the current pre-fader prefix");
			poll ();
			capture_insert (*insert, plan.channels, hash, plan.stages);
			if (++index == req.prefix.size ()) {
				break;
			}
		}
	}
	require (index == req.prefix.size (), "Missing disk reader or endpoint");
}

void
capture_regions (AudioTrack& track, Request const& req, Poll const& poll, Plan& plan, Digest& hash)
{
	auto& session = track.session ();
	auto const width = plan.channels.n_audio ();
	auto playlist = track.playlist ();
	require (playlist && !playlist->frozen (), "Missing or frozen playlist");
	auto regions = playlist->region_list ();
	require (regions && !regions->empty (), "Empty playlist");
	hash.text (playlist->id ().to_s ());
	hash.number (session.config.get_use_region_fades ());
	hash.number (regions->size ());
	std::set<SndFileSource const*> checked;
	for (auto const& region : *regions) {
		poll ();
		auto clip = std::dynamic_pointer_cast<AudioRegion> (region);
		require (clip && clip->time_domain () == AudioTime && clip->n_channels () == width &&
		         !clip->has_region_fx () && !clip->tail ().samples (), "Region FX, time domain or channel mismatch");
		auto const pos = clip->first_sample ();
		auto const len = clip->length_samples ();
		require (pos >= 0 && len > 0 && pos <= req.end && len <= req.end - pos && clip->start_sample () >= 0,
		         "Range does not cover the playlist");
		hash.text (clip->id ().to_s ());
		hash.number (pos);
		hash.number (len);
		hash.number (clip->start_sample ());
		hash.number (clip->layer ());
		hash.number (clip->opaque ());
		hash.number (clip->muted ());
		hash.real (clip->scale_amplitude ());
		hash.number (clip->envelope_active ());
		hash.number (clip->fade_in_active ());
		hash.number (clip->fade_out_active ());
		hash.points (*clip->envelope ());
		hash.points (*clip->fade_in ());
		hash.points (*clip->fade_out ());
		for (uint32_t c = 0; c < width; ++c) {
			auto src = std::dynamic_pointer_cast<SndFileSource> (clip->audio_source (c));
			require (src && !src->writable () && src->sample_rate () == session.sample_rate () &&
			         src->readable_length_samples () >= len && clip->start_sample () <= src->readable_length_samples () - len,
			         "Missing, writable, short or resampled source");
			if (checked.insert (src.get ()).second) {
				require (Glib::file_test (src->path (), Glib::FILE_TEST_IS_REGULAR), "Unavailable source file");
			}
			hash.text (src->id ().to_s ());
			hash.number (src->channel ());
			hash.real (src->gain ());
		}
		if (!clip->muted ()) {
			plan.clips.push_back (clip);
		}
	}
	std::sort (plan.clips.begin (), plan.clips.end (), [] (auto const& a, auto const& b) {
		return a->first_sample () < b->first_sample ();
	});
	samplepos_t last = 0;
	for (auto const& clip : plan.clips) {
		require (clip->first_sample () >= last, "Overlapping regions require playlist layer resolution");
		last = clip->first_sample () + clip->length_samples ();
	}
	require (!plan.clips.empty (), "No audible regions");
}

Plan
capture (AudioTrack& track, Request const& req, Poll const& poll)
{
	Session& session = track.session ();
	require (session.engine ().running () && !session.engine ().session () && !session.engine ().in_process_thread () &&
	         session.transport_stopped () && !session.get_record_enabled () &&
	         !session.loading () && !session.deletion_in_progress () &&
	         !track.rec_enable_control ()->get_value (), "Requires a detached, stopped offline session");
	require (track.freeze_state () != Track::Frozen && track.active () &&
	         track.disk_io_point () == DiskIOPreFader && track.time_domain () == AudioTime &&
	         !session.solo_selection_active (), "Unsupported disk, transport or playlist mode");
	require (!req.prefix.empty () && req.start >= 0 && req.end > req.start && req.tail >= 0 &&
	         req.block && req.block <= session.get_block_size (), "Invalid prefix, range or block size");

	Plan plan;
	plan.channels = track.n_channels ();
	auto const width = plan.channels.n_audio ();
	require ((width == 1 || width == 2) && !plan.channels.n_midi (), "Requires mono or stereo audio");
	/* Bound even the discarded preroll. Check before adding end and tail. */
	samplecnt_t const limit = 256 * 1024 * 1024 / (sizeof (Sample) * width);
	require (req.end <= limit && req.tail <= limit - req.end, "Offline span exceeds 256 MiB");

	Digest hash;
	hash.text ("ardour-prefix-v1:offline:reset-at-zero:f32");
	hash.number (std::fegetround ());
#ifdef __SSE__
	hash.number (_mm_getcsr () & 0xe040); // rounding, DAZ, FTZ, no sticky flags
#endif
	hash.text (track.id ().to_s ());
	hash.number (session.sample_rate ());
	hash.number (session.get_block_size ());
	hash.number (width);
	hash.number (req.start);
	hash.number (req.end);
	hash.number (req.tail);
	hash.number (req.block);
	hash.number (req.prefix.size ());
	hash.number (track.disk_io_point ());

	capture_route (track, req, poll, plan, hash);
	capture_regions (track, req, poll, plan, hash);
	plan.state = hash.sum.get_string ();
	return plan;
}

/* AudioPlaylist::read may mask short reads in release builds. With overlaps
 * excluded, read the same intersecting spans directly and check every count. */
std::string
pass (Session& session, Plan& plan, Request const& req, Poll const& poll,
      uint64_t& calls, Audio* output, Audio const* compare)
{
	bool const process = output || compare;
	if (process) {
		for (auto& stage : plan.stages) {
			stage.dsp = std::make_shared<LV2Plugin> (session.engine (), session, stage.original->c_plugin (), session.sample_rate ());
			stage.dsp->set_info (stage.original->get_info ());
			stage.dsp->set_non_realtime (true);
			require (!stage.dsp->set_block_size (req.block), "Cannot configure offline block size");
			for (auto const& port : stage.controls) {
				stage.dsp->set_parameter (port.index, port.value, 0);
			}
			stage.dsp->activate ();
		}
	}

	Digest input;
	input.text (plan.state);
	BufferSet buffers;
	buffers.ensure_buffers (plan.channels, req.block);
	buffers.set_count (plan.channels);
	std::vector<Sample> mix (req.block), gain (req.block);
	auto first = plan.clips.begin ();
	for (samplepos_t pos = 0; pos < req.end + req.tail; pos += req.block) {
		poll ();
		auto const end = std::min (pos + req.block, req.end + req.tail);
		while (first != plan.clips.end () && (*first)->first_sample () + (*first)->length_samples () <= pos) {
			++first;
		}
		for (uint32_t c = 0; c < plan.channels.n_audio (); ++c) {
			auto* data = buffers.get_audio (c).data ();
			std::fill_n (data, end - pos, 0.f);
			for (auto i = first; i != plan.clips.end () && (*i)->first_sample () < end; ++i) {
				auto& clip = **i;
				auto const start = std::max (pos, clip.first_sample ());
				auto const n = std::min (end, clip.first_sample () + clip.length_samples ()) - start;
				if (n <= 0 || clip.read_at (data + (start - pos), mix.data (), gain.data (), start, n, c) != n) {
					throw Stop {Status::Failed, "Short region read"};
				}
			}
			for (samplecnt_t j = 0; j < end - pos; ++j) {
				require (std::isfinite (data[j]), "Non-finite source PCM");
			}
			input.bytes (data, (end - pos) * sizeof (Sample));
		}
		if (!process) {
			continue;
		}
		for (auto& stage : plan.stages) {
			stage.run (buffers, pos, end, calls);
		}
		if (end <= req.start) {
			continue;
		}
		auto const start = std::max (pos, req.start);
		auto const count = end - start;
		for (uint32_t c = 0; c < plan.channels.n_audio (); ++c) {
			auto const* data = buffers.get_audio (c).data (start - pos);
			auto const offset = start - req.start;
			if (compare) {
				if (std::memcmp (data, (*compare)[c].data () + offset, count * sizeof (Sample))) {
					throw Stop {Status::Stale, "Fresh renders differ"};
				}
			} else {
				for (samplecnt_t j = 0; j < count; ++j) {
					require (std::isfinite (data[j]), "Non-finite processed PCM");
				}
				std::copy_n (data, count, (*output)[c].data () + offset);
			}
		}
	}
	for (auto& stage : plan.stages) {
		stage.dsp.reset ();
	}
	return input.sum.get_string ();
}

/* LV2Plugin::connect_and_run needs the host's per-thread scratch buffers.
 * Borrow them only for DSP and return them on errors and cancellation. */
struct Buffers {
	ProcessThread* loan;
	explicit Buffers (Session& s)
		: loan (ProcessThread::have_thread_buffers () ? nullptr : s.engine ().main_thread ()) {
		if (loan) {
			loan->get_buffers ();
		}
	}
	~Buffers () {
		if (loan && ProcessThread::have_thread_buffers ()) {
			loan->drop_buffers ();
		}
	}
};

} // namespace

void
AudioTrackFreeze::unfreeze ()
{
	++_generation;
	_audio.reset ();
	_key.clear ();
	_checksum.clear ();
}

AudioTrackFreeze::Result
AudioTrackFreeze::render (Request const& request, Action action, Cancel cancelled)
{
	Result result;
	auto const generation = _generation;
	Poll const poll = [&] {
		if ((cancelled && cancelled (result.dsp_calls)) || generation != _generation) {
			throw Stop {Status::Cancelled, "Freeze cancelled"};
		}
	};

	try {
		/* The caller can change its selection from the cancellation callback.
		 * Keep the original bounds and block size for every pass. */
		Request const req (request);
		poll ();
		require (action == Action::ReadFrozen || action == Action::Render || action == Action::Freeze, "Invalid action");
		if (action == Action::ReadFrozen && !_audio) {
			throw Stop {Status::Empty, "No frozen audio"};
		}
		auto plan = capture (_track, req, poll);
		auto& session = _track.session ();
		if (action == Action::ReadFrozen) {
			result.key = pass (session, plan, req, poll, result.dsp_calls, nullptr, nullptr);
			poll ();
			if (_key != result.key || _checksum != checksum (*_audio)) {
				unfreeze ();
				throw Stop {Status::Stale, "Frozen input or output changed"};
			}
			poll ();
			result.status = Status::Hit;
			result.audio = _audio;
			return result;
		}

		Buffers buffers (session);
		require (ProcessThread::have_thread_buffers (), "Offline engine buffers unavailable");
		auto audio = std::make_shared<Audio> (plan.channels.n_audio ());
		for (auto& channel : *audio) {
			channel.resize (req.end + req.tail - req.start);
		}
		result.key = pass (session, plan, req, poll, result.dsp_calls, audio.get (), nullptr);
		poll ();
		if (action == Action::Freeze) {
			auto verify = capture (_track, req, poll);
			if (plan.state != verify.state ||
			    result.key != pass (session, verify, req, poll, result.dsp_calls, nullptr, audio.get ())) {
				throw Stop {Status::Stale, "Inputs changed during verification"};
			}
			auto digest = checksum (*audio);
			auto key = result.key;
			poll ();
			if (capture (_track, req, poll).state != plan.state) {
				throw Stop {Status::Stale, "Inputs changed before publication"};
			}
			poll ();
			_key.swap (key);
			_checksum.swap (digest);
			_audio = audio;
			result.status = Status::Frozen;
		} else {
			result.status = Status::Rendered;
		}
		result.audio = audio;
	} catch (Stop const& stop) {
		result.status = stop.status;
		result.reason = stop.reason;
	} catch (std::exception const& error) {
		result.reason = error.what ();
	} catch (...) {
		result.reason = "Offline render failed";
	}
	return result;
}
