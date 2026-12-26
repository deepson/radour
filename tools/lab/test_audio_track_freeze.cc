// SPDX-License-Identifier: GPL-3.0-or-later
#include <cmath>
#include <cstring>
#include <fstream>
#include <iostream>
#include <limits>
#include <sndfile.h>

#include "ardour/amp.h"
#include "ardour/ardour.h"
#include "ardour/audio_buffer.h"
#include "ardour/audio_track.h"
#include "ardour/audio_track_freeze.h"
#include "ardour/audioengine.h"
#include "ardour/audioregion.h"
#include "ardour/automation_list.h"
#include "ardour/butler.h"
#include "ardour/gain_control.h"
#include "ardour/lv2_plugin.h"
#include "ardour/midi_state_tracker.h"
#include "ardour/playlist.h"
#include "ardour/plugin_insert.h"
#include "ardour/region_factory.h"
#include "ardour/session.h"
#include "ardour/sndfilesource.h"
#include "ardour/source_factory.h"
#include "test_ui.h"

/* Keep the same NDEBUG as Waf for ABI-sensitive headers. */
#undef NDEBUG
#include <cassert>
using namespace ARDOUR;
using namespace Temporal;
using namespace std;

using Freeze = AudioTrackFreeze;
using Status = Freeze::Status;
using Action = Freeze::Action;
#define expect(result, expected) check_status (__LINE__, result, expected)

static Freeze::Audio
suffix (AudioTrack& track, PluginInsert& eq, Freeze::Audio const& input, pframes_t block)
{
	auto thread = track.session ().engine ().main_thread ();
	thread->get_buffers ();
	auto channels = track.n_channels ();
	BufferSet buffers;
	buffers.ensure_buffers (channels, block);
	buffers.set_count (channels);
	Freeze::Audio audio = input;
	auto const end = samplecnt_t (input.front ().size ());
	for (samplepos_t pos = 0; pos < end; pos += block) {
		auto n = min<samplecnt_t> (block, end - pos);
		for (uint32_t c = 0; c < channels.n_audio (); ++c) {
			buffers.get_audio (c).read_from (input[c].data () + pos, n);
		}
		eq.run (buffers, pos, pos + n, 1., n, true);
		for (uint32_t c = 0; c < channels.n_audio (); ++c) {
			copy_n (buffers.get_audio (c).data (), n, audio[c].data () + pos);
		}
	}
	thread->drop_buffers ();
	return audio;
}


static void
check_status (int line, Freeze::Result const& result, Status expected)
{
	if (result.status != expected) {
		cerr << "Line " << line << " expected " << int (expected) << ", got " << int (result.status) << " " << result.reason << endl;
		abort ();
	}
	assert (bool (result.audio) == (expected == Status::Rendered || expected == Status::Frozen || expected == Status::Hit));
}

static bool
equal_pcm (Freeze::Audio const& a, Freeze::Audio const& b)
{
	if (a.size () != b.size ()) {
		return false;
	}
	for (size_t c = 0; c < a.size (); ++c) {
		if (a[c].size () != b[c].size () || memcmp (a[c].data (), b[c].data (), a[c].size () * sizeof (Sample))) {
			return false;
		}
	}
	return true;
}

/* Independent reference: the real pre-existing AudioPlaylist::read ->
 * Route::bounce_process -> PluginInsert::run path. Only run once, on virgin
 * inserts that have never seen even a silent cycle from the backend. */
static Freeze::Audio
reference (AudioTrack& track, shared_ptr<Processor> endpoint, Freeze::Request const& req)
{
	assert (!ProcessThread::have_thread_buffers ());
	auto thread = track.session ().engine ().main_thread ();
	thread->get_buffers ();
	auto channels = track.n_channels ();
	BufferSet buffers;
	buffers.ensure_buffers (channels, req.block);
	buffers.set_count (channels);
	MidiNoteTracker tracker;
	/* Settle only the hidden trim at 0 dB. No plugin preroll. */
	for (int i = 0; i < 32; ++i) {
		buffers.silence (req.block, 0);
		track.trim ()->run (buffers, 0, req.block, 1., req.block, true);
	}
	Freeze::Audio audio (channels.n_audio ());
	auto const end = req.end + req.tail;
	for (samplepos_t pos = 0; pos < end; pos += req.block) {
		auto n = min<samplecnt_t> (req.block, end - pos);
		assert (!track.export_stuff (buffers, pos, n, endpoint, true, false, true, tracker));
		for (uint32_t c = 0; c < channels.n_audio (); ++c) {
			auto data = buffers.get_audio (c).data ();
			audio[c].insert (audio[c].end (), data, data + n);
		}
	}
	thread->drop_buffers ();
	return audio;
}

static shared_ptr<AutomationControl>
port (shared_ptr<PluginInsert> insert, uint32_t index)
{
	auto ac = insert->automation_control (Evoral::Parameter (PluginAutomation, 0, index));
	assert (ac);
	return ac;
}

/* Independent second check with Ardour's own automation splitting, bounce
 * block size and actual Float32 files. Keep this track in a separate process. */
static void
automated_bounce (Session& session, AudioTrack& track, Freeze::Request const& req, shared_ptr<PluginInsert> eq)
{
	assert (session.config.get_native_file_data_format () == FormatFloat);
	auto gain = port (eq, 1);
	gain->alist ()->fast_simple_add (timepos_t (0), -6.);
	gain->alist ()->fast_simple_add (timepos_t (8191), 8.);
	gain->alist ()->fast_simple_add (timepos_t (8192), 3.);
	gain->alist ()->fast_simple_add (timepos_t (8319), -10.);
	gain->alist ()->fast_simple_add (timepos_t (42000), 12.);
	gain->set_automation_state (Play);
	assert (gain->automation_playback ());

	Freeze cache (track);
	auto cold = cache.render (req, Action::Freeze);
	expect (cold, Status::Frozen);
	auto hit = cache.render (req, Action::ReadFrozen);
	expect (hit, Status::Hit);
	assert (!hit.dsp_calls);
	auto const frames = req.end + req.tail;

	/* Leave the ACE inserts pristine while settling the trim. */
	BufferSet silence;
	silence.ensure_buffers (track.n_channels (), req.block);
	silence.set_count (track.n_channels ());
	silence.silence (req.block, 0);
	track.trim ()->run (silence, 0, req.block, 1., req.block, true);

	InterThreadInfo itt;
	SourceList rendered;
	auto region = session.write_one_track (track, 0, frames, false, rendered, itt, eq, true, false, true, "reference");
	assert (region && rendered.size () == 1);
	auto wav = dynamic_pointer_cast<SndFileSource> (rendered.front ());
	assert (wav && wav->readable_length_samples () == frames);
	Freeze::Audio reference (1, vector<Sample> (frames));
	assert (wav->read (reference[0].data (), 0, frames) == frames);
	assert (equal_pcm (reference, *hit.audio));
	cout << "PASS mono automated Session::write_one_track vs cached Float32, " << frames << " frames" << endl;
}

/* A user-chosen boundary on the same synthetic session as the regression. */
static void
demo (Freeze& cache, Freeze::Request req, PluginInsert& eq, string const& mode, string const& dir)
{
	if (mode == "expander") {
		req.prefix.resize (1);
	} else if (mode == "eq") {
		req.prefix.push_back (eq.id ());
	} else {
		assert (mode == "reverb");
	}

	auto direct = cache.render (req, Action::Render);
	expect (direct, Status::Rendered);
	auto cold = cache.render (req, Action::Freeze);
	expect (cold, Status::Frozen);
	auto hit = cache.render (req, Action::ReadFrozen);
	expect (hit, Status::Hit);
	assert (!hit.dsp_calls && equal_pcm (*direct.audio, *hit.audio));
	cache.unfreeze ();
	expect (cache.render (req, Action::ReadFrozen), Status::Empty);

	SF_INFO info {};
	info.channels = 2;
	info.samplerate = 48000;
	info.format = SF_FORMAT_WAV | SF_FORMAT_FLOAT;
	auto file = sf_open ((dir + "/verified.wav").c_str (), SFM_WRITE, &info);
	assert (file);
	auto const frames = req.end + req.tail;
	vector<Sample> interleaved;
	interleaved.reserve (2 * frames);
	for (samplepos_t i = 0; i < frames; ++i) {
		interleaved.push_back ((*hit.audio)[0][i]);
		interleaved.push_back ((*hit.audio)[1][i]);
	}
	assert (sf_writef_float (file, interleaved.data (), frames) == frames && sf_close (file) == 0);
	cout << "PASS through " << mode << ", Float32 stereo, " << frames << " frames. DSP calls "
	     << direct.dsp_calls << "/" << cold.dsp_calls << "/" << hit.dsp_calls << endl;
}

static void
exercise (Session& session, string const& dir, string const& mode)
{
	bool const mono = mode == "mono";
	int const width = mono ? 1 : 2;
	auto track = session.new_audio_track (width, width, nullptr, 1, "Speaker", PresentationInfo::max_order).front ();
	Freeze cache (*track);
	Freeze::Request req {{}, 0, 0, 3171, 256};
	expect (cache.render (req, Action::Render), Status::Refused);
	session.engine ().set_session (nullptr);
	session.butler ()->wait_until_finished ();

	unique_ptr<PluginInfoList> plugins (LV2PluginInfo::discover ([] (auto, auto, auto, auto) {}));
	auto add = [&] (string uri) {
		auto it = find_if (plugins->begin (), plugins->end (), [&] (auto const& info) { return info->unique_id == uri; });
		assert (it != plugins->end ());
		auto p = (*it)->load (session);
		assert (p);
		auto pi = make_shared<PluginInsert> (session, *track, p);
		assert (track->add_processor (pi, PreFader) == 0);
		pi->enable (true);
		return pi;
	};
	auto expander = add (mono ? "urn:ardour:a-comp" : "urn:ardour:a-exp#stereo");
	auto reverb = mono ? nullptr : add ("urn:ardour:a-reverb");
	auto eq = add ("urn:ardour:a-eq");
	req.prefix = {expander->id (), mono ? eq->id () : reverb->id ()};

	SourceList sources;
	for (int c = 0; c < width; ++c) {
		auto source = SourceFactory::createWritable (DataType::AUDIO, session, dir + "/voice" + to_string (c) + ".wav", 48000);
		auto file = dynamic_pointer_cast<SndFileSource> (source);
		assert (file);
		vector<Sample> samples (8192);
		for (size_t i = 0; i < samples.size (); ++i) {
			samples[i] = .25 * sin (.057 * i * (c + 1)) + (i % 251 == 0 ? .7 : 0.);
		}
		assert (file->write (samples.data (), samples.size ()) == samplecnt_t (samples.size ()));
		file->flush ();
		file->mark_immutable ();
		sources.push_back (source);
	}

	auto playlist = track->playlist ();
	vector<shared_ptr<AudioRegion>> clips;
	samplepos_t pos = 13;
	playlist->freeze ();
	for (int i = 0; i < 500; ++i) {
		PBD::PropertyList props;
		props.add (Properties::name, string ("Phrase ") + to_string (i));
		props.add (Properties::start, timepos_t (7 * i));
		props.add (Properties::length, timecnt_t (211));
		auto region = dynamic_pointer_cast<AudioRegion> (RegionFactory::create (sources, props));
		assert (region);
		playlist->add_region (region, timepos_t (pos));
		clips.push_back (region);
		pos += 211 + ((i % 3) ? 0 : 79);
	}
	playlist->thaw ();
	req.end = clips.back ()->first_sample () + 211;
	assert (playlist->region_list ()->size () == 500);
	clips[0]->set_scale_amplitude (.8f);
	clips[3]->set_envelope_active (true);
	assert (clips[3]->envelope ()->editor_add (timepos_t (100), .5, false));

	session.set_session_extents (timepos_t (0), timepos_t (req.end + req.tail));
	if (mono) {
		req.block = 8192;
		automated_bounce (session, *track, req, eq);
		session.butler ()->wait_until_finished ();
		return;
	}

	if (mode != "stereo") {
		port (eq, 1)->set_value (8, PBD::Controllable::NoGroup);
		demo (cache, req, *eq, mode, dir);
		session.butler ()->wait_until_finished ();
		return;
	}

	auto baseline = reference (*track, reverb, req);
	session.unset_dirty ();
	auto const depth = session.undo_depth ();
	auto fresh = cache.render (req, Action::Render);
	expect (fresh, Status::Rendered);
	assert (fresh.dsp_calls > 0);
	assert (baseline.size () == fresh.audio->size () && baseline[0].size () == fresh.audio->front ().size ());
	for (int c = 0; c < width; ++c) {
		auto mismatch = std::mismatch (baseline[c].begin (), baseline[c].end (), (*fresh.audio)[c].begin (), (*fresh.audio)[c].end ());
		if (mismatch.first != baseline[c].end () && mismatch.second != (*fresh.audio)[c].end ()) {
			cerr << "First difference " << c << " @ " << distance (baseline[c].begin (), mismatch.first)
			     << " " << *mismatch.first << " vs " << *mismatch.second << endl;
		}
	}
	assert (equal_pcm (baseline, *fresh.audio));
	auto cold = cache.render (req, Action::Freeze);
	expect (cold, Status::Frozen);
	assert (cold.dsp_calls == fresh.dsp_calls * 2 && equal_pcm (baseline, *cold.audio));
	auto hit = cache.render (req, Action::ReadFrozen);
	expect (hit, Status::Hit);
	assert (hit.audio == cold.audio && hit.dsp_calls == 0);
	cout << "PASS 500 regions " << baseline[0].size () << " frames per channel, DSP calls "
	     << fresh.dsp_calls << "/" << cold.dsp_calls << "/" << hit.dsp_calls << endl;
	assert (!session.dirty () && session.undo_depth () == depth);
	assert (track->playlist () == playlist && track->freeze_state () == Track::NoFreeze);
	assert (!ProcessThread::have_thread_buffers ());
	assert (any_of (baseline[0].begin () + req.end, baseline[0].end (), [] (Sample x) { return abs (x) > .0001; }));

	/* Keep the expensive prefix and render only the edited downstream EQ.
	 * Compare with a fresh render through all three inserts. */
	clips.front ()->set_name ("Renamed take");
	expander->set_name ("Dialogue");
	track->gain_control ()->set_value (.6, PBD::Controllable::NoGroup);
	port (eq, 1)->set_value (8, PBD::Controllable::NoGroup);
	hit = cache.render (req, Action::ReadFrozen);
	expect (hit, Status::Hit);
	assert (hit.dsp_calls == 0 && hit.key == cold.key);
	auto full = req;
	full.prefix.push_back (eq->id ());
	auto through_eq = cache.render (full, Action::Render);
	expect (through_eq, Status::Rendered);
	assert (through_eq.key != hit.key && !equal_pcm (*through_eq.audio, *hit.audio));
	assert (equal_pcm (*through_eq.audio, suffix (*track, *eq, *hit.audio, req.block)));
	auto unchanged = cache.render (req, Action::ReadFrozen);
	expect (unchanged, Status::Hit);
	assert (equal_pcm (*unchanged.audio, baseline));

	/* Explicit cutoff, warmup through all earlier takes, and the final short
	 * block. Rendering a late excerpt must not reset the reverb at the cut. */
	auto excerpt = req;
	excerpt.start = clips[345]->first_sample () + 37;
	auto late = cache.render (excerpt, Action::Render);
	expect (late, Status::Rendered);
	assert (late.key != cold.key);
	for (uint32_t c = 0; c < 2; ++c) {
		assert ((*late.audio)[c].size () == baseline[c].size () - excerpt.start);
		assert (!memcmp ((*late.audio)[c].data (), baseline[c].data () + excerpt.start, (*late.audio)[c].size () * sizeof (Sample)));
	}
	auto shortened = req;
	--shortened.tail;
	auto short_result = cache.render (shortened, Action::Render);
	expect (short_result, Status::Rendered);
	assert (short_result.key != fresh.key && short_result.audio->front ().size () + 1 == baseline.front ().size ());
	auto reblocked = req;
	reblocked.block /= 2;
	auto alternate = cache.render (reblocked, Action::Render);
	expect (alternate, Status::Rendered);
	assert (alternate.key != cold.key);

	auto invalid = req;
	invalid.prefix.clear ();
	expect (cache.render (invalid, Action::Freeze), Status::Refused);
	invalid = req;
	reverse (invalid.prefix.begin (), invalid.prefix.end ());
	expect (cache.render (invalid, Action::ReadFrozen), Status::Refused);
	invalid = req;
	invalid.prefix.push_back (reverb->id ());
	expect (cache.render (invalid, Action::Render), Status::Refused);
	invalid = req;
	invalid.end -= 1;
	expect (cache.render (invalid, Action::Freeze), Status::Refused);
	invalid = req;
	invalid.block = 0;
	expect (cache.render (invalid, Action::Freeze), Status::Refused);
	invalid = req;
	invalid.tail = numeric_limits<samplecnt_t>::max ();
	expect (cache.render (invalid, Action::Freeze), Status::Refused);

	auto set = [] (shared_ptr<AutomationControl> ac, double value) {
		ac->set_value (value, PBD::Controllable::NoGroup);
	};
	set (port (expander, 9), 1.);
	expect (cache.render (req, Action::ReadFrozen), Status::Refused);
	set (port (expander, 9), 0.);
	reverb->set_user_latency (1);
	expect (cache.render (req, Action::ReadFrozen), Status::Refused);
	reverb->unset_user_latency ();
	set (track->trim_control (), .9);
	expect (cache.render (req, Action::ReadFrozen), Status::Refused);
	set (track->trim_control (), 1.);
	auto original_map = reverb->input_map (0);
	ChanMapping swapped;
	swapped.set (DataType::AUDIO, 0, 1);
	swapped.set (DataType::AUDIO, 1, 0);
	reverb->set_input_map (0, swapped);
	expect (cache.render (req, Action::ReadFrozen), Status::Refused);
	reverb->set_input_map (0, original_map);
	expect (cache.render (req, Action::ReadFrozen), Status::Hit);

	/* Cancelling either pass cannot replace a previously verified entry. */
	auto changing_selection = req;
	auto original = cache.render (changing_selection, Action::ReadFrozen, [&] (uint64_t) {
		changing_selection.block = 0;
		return false;
	});
	expect (original, Status::Hit);
	auto cancelled = cache.render (req, Action::Freeze, [] (uint64_t calls) { return calls > 0; });
	expect (cancelled, Status::Cancelled);
	assert (cancelled.dsp_calls > 0 && cancelled.dsp_calls < fresh.dsp_calls);
	cancelled = cache.render (req, Action::Freeze, [&] (uint64_t calls) { return calls > fresh.dsp_calls; });
	expect (cancelled, Status::Cancelled);
	assert (cancelled.dsp_calls > fresh.dsp_calls);
	expect (cache.render (req, Action::ReadFrozen), Status::Hit);
	cout << "PASS suffix EQ, preroll, tail, routing, latency, limits, cancellation" << endl;

	/* All invalidations below must cost zero DSP until an explicit rebuild.
	 * Each subsequent result is checked against an uncached pass. */
	auto changed = [&] () {
		auto stale = cache.render (req, Action::ReadFrozen);
		expect (stale, Status::Stale);
		assert (!stale.dsp_calls);
		expect (cache.render (req, Action::ReadFrozen), Status::Empty);
		auto direct = cache.render (req, Action::Render);
		auto next = cache.render (req, Action::Freeze);
		auto cached = cache.render (req, Action::ReadFrozen);
		expect (direct, Status::Rendered);
		expect (next, Status::Frozen);
		expect (cached, Status::Hit);
		assert (cached.key == direct.key && cached.dsp_calls == 0);
		assert (equal_pcm (*direct.audio, *cached.audio));
		return next;
	};
	clips[0]->set_scale_amplitude (.3f);
	auto gain = changed ();
	assert (!equal_pcm (*gain.audio, baseline));
	assert (memcmp ((*gain.audio)[0].data () + 2048, baseline[0].data () + 2048, 2048 * sizeof (Sample)));
	clips[20]->set_fade_out (FadeLinear, 79);
	auto fade = changed ();
	assert (!equal_pcm (*gain.audio, *fade.audio));
	assert (clips[3]->envelope ()->editor_add (timepos_t (155), .25, false));
	auto envelope = changed ();
	assert (!equal_pcm (*fade.audio, *envelope.audio));
	set (port (expander, 4), -15.);
	auto parameter = changed ();
	assert (!equal_pcm (*envelope.audio, *parameter.audio));
	reverb->enable (false);
	auto bypass = changed ();
	assert (!equal_pcm (*bypass.audio, *parameter.audio));
	reverb->enable (true);
	auto restored = changed ();
	assert (equal_pcm (*restored.audio, *parameter.audio));

	auto blend = port (reverb, 4);
	auto edge = clips[17]->first_sample ();
	assert (edge % req.block);
	blend->alist ()->fast_simple_add (timepos_t (0), .3);
	blend->alist ()->fast_simple_add (timepos_t (edge), .9);
	blend->alist ()->fast_simple_add (timepos_t (edge + 1), .2);
	blend->set_automation_state (Play);
	auto automated = changed ();
	assert (!equal_pcm (*restored.audio, *automated.audio));
	assert (automated.dsp_calls == restored.dsp_calls + 4);
	assert (blend->alist ()->editor_add (timepos_t (edge + 93), .75, false));
	auto second = changed ();
	assert (!equal_pcm (*automated.audio, *second.audio));
	blend->set_automation_state (Touch);
	expect (cache.render (req, Action::ReadFrozen), Status::Refused);
	blend->set_automation_state (Play);
	expect (cache.render (req, Action::ReadFrozen), Status::Hit);

	/* Edit exactly one sample without changing source ID, name or length. */
	session.butler ()->wait_until_finished ();
	auto source = dynamic_pointer_cast<FileSource> (sources.front ());
	source->close ();
	SF_INFO info {};
	auto file = sf_open (source->path ().c_str (), SFM_RDWR, &info);
	assert (file && info.channels == 1 && info.frames == 8192);
	assert (sf_seek (file, 100, SEEK_SET) == 100);
	float sample = -.875f;
	assert (sf_writef_float (file, &sample, 1) == 1 && sf_close (file) == 0);
	auto edited = changed ();
	assert (!equal_pcm (*edited.audio, *second.audio));
	cout << "PASS region gain, fade, envelope, parameters, bypass, automation, source bytes" << endl;

	/* Simulate damaged cached memory. The underlying allocation is mutable
	 * only for this fault injection, consumers get const audio. */
	auto broken = const_pointer_cast<Freeze::Audio> (edited.audio);
	(*broken)[1][1000] += .125f;
	auto clean = changed ();
	assert (clean.key == edited.key && !equal_pcm (*clean.audio, *broken));
	/* Drop the entry after the last DSP call, just before publication. */
	cancelled = cache.render (req, Action::Freeze, [&] (uint64_t calls) {
		if (calls == clean.dsp_calls) {
			cache.unfreeze ();
		}
		return false;
	});
	expect (cancelled, Status::Cancelled);
	expect (cache.render (req, Action::ReadFrozen), Status::Empty);
	expect (cache.render (req, Action::Freeze, [] (uint64_t) { return true; }), Status::Cancelled);
	expect (cache.render (req, Action::ReadFrozen), Status::Empty);
	auto thawed = cache.render (req, Action::Render);
	expect (thawed, Status::Rendered);
	assert (equal_pcm (*clean.audio, *thawed.audio));

	/* Only the driver's private copy. Change the fingerprint by swapping
	 * filenames while the original is mapped. Never load the substitute. */
	auto binary = dir + "/plugins/LV2/a-reverb.lv2/a-reverb.so";
	auto saved = binary + ".saved";
	expect (cache.render (req, Action::Freeze), Status::Frozen);
	assert (!rename (binary.c_str (), saved.c_str ()));
	{
		ofstream other (binary, ios::binary);
		other << "stand-in for a different build";
		assert (other.good ());
	}
	auto stale_binary = cache.render (req, Action::ReadFrozen);
	assert (!rename (saved.c_str (), binary.c_str ()));
	expect (stale_binary, Status::Stale);
	assert (!stale_binary.dsp_calls && stale_binary.key != thawed.key);

	/* A late removal must also reject the already-computed job. */
	bool removed = false;
	auto withdrawn = cache.render (req, Action::Freeze, [&] (uint64_t calls) {
		if (!removed && calls == clean.dsp_calls) {
			assert (!rename (binary.c_str (), saved.c_str ()));
			removed = true;
		}
		return false;
	});
	assert (removed && !rename (saved.c_str (), binary.c_str ()));
	expect (withdrawn, Status::Refused);
	expect (cache.render (req, Action::ReadFrozen), Status::Empty);
	cout << "PASS changed binary and withdrawn plugin before publication" << endl;

	auto path = source->path ();
	auto absent = path + ".temporarily-moved";
	assert (!rename (path.c_str (), absent.c_str ()));
	auto missing = cache.render (req, Action::Freeze);
	assert (!rename (absent.c_str (), path.c_str ()));
	expect (missing, Status::Refused);

	clips[2]->set_position (clips[1]->position ());
	expect (cache.render (req, Action::Freeze), Status::Refused);
	assert (track->playlist () == playlist && playlist->region_list ()->size () == 500);
	assert (track->freeze_state () == Track::NoFreeze && !ProcessThread::have_thread_buffers ());
	cout << "PASS corruption, unfreeze, pre-cancel, overlap, original playlist intact" << endl;
	session.butler ()->wait_until_finished ();
}

int main (int argc, char** argv)
{
	assert (argc == 3 && ifstream (string (argv[1]) + "/.freeze-fixture"));
	assert (ARDOUR::init (true, ""));
	bool const mono = string (argv[2]) == "mono";
	Temporal::reset ();
	{
		TestUI ui;
		auto engine = AudioEngine::instance ();
		assert (engine && engine->set_backend ("None (Dummy)", "Prefix freeze", ""));
		assert (!engine->set_sample_rate (48000) && !engine->set_buffer_size (mono ? 8192 : 1024) && !engine->start ());
		{
			BusProfile profile;
			profile.master_out_channels = 2;
			Session session (*engine, string (argv[1]) + "/Freeze", "Freeze", &profile);
			exercise (session, argv[1], argv[2]);
		}
		engine->stop ();
	}
	ARDOUR::cleanup ();
}
