// SPDX-License-Identifier: GPL-3.0-or-later
// ROLL-03. Like gtk2_ardour/note_player.cc, use the playback filter and
// the track's immediate-event queue. No port rewiring or MIDI recording.
// All mutations and the timer run on the engine owner's main context.
struct PianoKey {
    std::shared_ptr<MidiTrack> track;
    std::array<uint8_t,3> off;
    std::chrono::steady_clock::time_point deadline;

    bool release () const {
        return track->write_immediate_event (Evoral::MIDI_EVENT,off.size (),off.data ());
    }
};

std::vector<PianoKey> piano_keys;
sigc::connection piano_timer;
samplepos_t piano_flush = 0;

bool release_piano_keys (bool all) {
    auto now = std::chrono::steady_clock::now ();
    for (auto i = piano_keys.begin (); i != piano_keys.end ();) {
        if ((all || now >= i->deadline) && i->release ()) {
            i = piano_keys.erase (i);
            piano_flush = session.engine ().processed_samples () + 2 * session.get_block_size ();
        } else {
            ++i;
        }
    }
    return !piano_keys.empty ();
}

void finish_piano_keys () {
    piano_timer.disconnect ();
    if (!piano_keys.empty ())
        owner.await ([this] { return !release_piano_keys (true); }, "piano note release");
    if (piano_flush && session.engine ().running ())
        owner.await ([this] { return session.engine ().processed_samples () >= piano_flush; }, "piano note flush");
    piano_flush = 0;
}

std::shared_ptr<MidiTrack> piano_track (Json const& a) const {
    require (a.contains ("clip") && a["clip"].is_string (), "unknown_clip");
    std::shared_ptr<MidiTrack> track;
    midi_regions ([&] (auto t, auto c) {
        if (a["clip"] == c->id ().to_s ()) {
            require (!track, "shared_playlist");
            track = t;
        }
    });
    require (bool (track), "unknown_clip");
    return track;
}

bool play_piano_key (Json const& a) {
    if (a.is_null ()) {
        finish_piano_keys ();
        return true;
    }
    require (!capture && !audition && !delivery && !fader_pass && !armed () && stopped () &&
             requested_scene < 0 && !session.config.get_external_sync () && !holding_keys (), "stop_first");
    auto track = piano_track (a);
    require (track->active () && !frozen_track (track), "protected_clip");
    require (a.contains ("key") && a["key"].is_number_unsigned () && a["key"] < 128 &&
             a.contains ("velocity") && a["velocity"].is_number_unsigned () && a["velocity"] > 0 && a["velocity"] < 128 &&
             a.contains ("channel") && a["channel"].is_number_unsigned () && a["channel"] < 16, "invalid_keys");
    uint8_t on[] {uint8_t (0x90 | a["channel"].get<unsigned> ()),a["key"].get<uint8_t> (),a["velocity"].get<uint8_t> ()};
    if (track->playback_filter ().filter (on,sizeof on)) return false;
    PianoKey next {track, {uint8_t (on[0]-0x10),on[1],0}, std::chrono::steady_clock::now () + 100ms};
    // Reserve room and arm the release callback *before* sending an attack.
    // A rapid re-strike or two channels forced to one must not steal an off.
    piano_keys.reserve (32);
    for (auto i = piano_keys.begin (); i != piano_keys.end (); ++i) {
        if (i->track != track || i->off != next.off) continue;
        require (i->release (), "keyboard_paused");
        piano_flush = session.engine ().processed_samples () + 2 * session.get_block_size ();
        piano_keys.erase (i);
        break;
    }
    require (piano_keys.size () < 32, "keyboard_paused");
    if (!piano_timer.connected ())
        piano_timer = owner.piano_timeout ([this] { return release_piano_keys (false); });
    require (piano_timer.connected () && track->write_immediate_event (Evoral::MIDI_EVENT,sizeof on,on), "keyboard_paused");
    piano_keys.push_back (std::move (next));
    return true;
}

static char const* note_mode_name (NoteMode m) {
    return m == Percussive ? "percussive" : "sustained";
}
void set_note_mode (Json const& a,uint64_t& revision) {
    auto track = piano_track (a);
    require (a.contains ("before") && a.contains ("after") && (a["after"] == "sustained" || a["after"] == "percussive"), "invalid_note_mode");
    auto before = track->note_mode ();
    require (a["before"] == note_mode_name (before), "stale_note_mode");
    auto after = a["after"] == "sustained" ? Sustained : Percussive;
    if (before == after) return;
    edit ({[this,id=track->id (),before,after] (double forward) {
        auto track = editable_midi_track (id);
        require (track->note_mode () == (forward ? before : after), "stale_note_mode");
        track->set_note_mode (forward ? after : before);
        session.set_dirty ();
    },0,1},revision);
}
