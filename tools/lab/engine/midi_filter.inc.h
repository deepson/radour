// SPDX-License-Identifier: GPL-3.0-or-later
// INST-01. Use the same two independent channel selectors as Ardour.
// Masks are per MIDI channel, unrelated to the number of MIDI ports.
static Json midi_filter_snapshot (Strip const& r) {
    auto t=std::dynamic_pointer_cast<MidiTrack> (r);
    if (!t) return nullptr;
    auto filter=[](ChannelMode mode,uint16_t mask) {
        return Json {{"mode",mode==ForceChannel ? "force" : mode==FilterChannels ? "filter" : "all"},
                     {"mask",mask}};
    };
    return {{"input",filter (t->get_capture_channel_mode (),t->get_capture_channel_mask ())},
            {"playback",filter (t->get_playback_channel_mode (),t->get_playback_channel_mask ())}};
}

// Only note chase is a per-track setting. The global permission belongs
// to the user profile. The two switches are independent in Ardour sessions.
static Json midi_chase_snapshot (Strip const& r) {
    auto t=std::dynamic_pointer_cast<MidiTrack> (r);
    if (!t) return nullptr;
    return {{"enabled",t->chase_notes ()},{"available",Config->get_midi_chase ()}};
}

std::shared_ptr<MidiTrack> editable_midi_track (PBD::ID const& id) {
    auto t=std::dynamic_pointer_cast<MidiTrack> (session.route_by_id (id));
    require (bool (t),"invalid_midi_filter");
    require (!armed (),"disarm_filter");
    require (stopped () && graph_editable (),"stop_first");
    require (!holding_keys (),"release_keys");
    require (!frozen_track (t),"frozen_track");
    return t;
}

void edit_midi_chase (Strip const& r,Json const& a,uint64_t& revision) {
    auto t=std::dynamic_pointer_cast<MidiTrack> (r);
    require (t && a.contains ("enabled") && a["enabled"].is_boolean (),"invalid_midi_chase");
    bool target=a["enabled"].get<bool> ();
    bool old=t->chase_notes ();
    if (old==target) return;
    edit ({[this,id=t->id ()](double v) {
        editable_midi_track (id)->set_chase_notes (v!=0);
    },double (old),double (target)},revision);
}

void edit_midi_filter (Strip const& r,Json const& a,uint64_t& revision) {
    auto t=std::dynamic_pointer_cast<MidiTrack> (r);
    require (t && a.contains ("source") && (a["source"]=="input" || a["source"]=="playback") &&
             a.contains ("mode") && a.contains ("mask") && a["mask"].is_number_integer () &&
             a["mask"]>=0 && a["mask"]<=65535,"invalid_midi_filter");
    bool input=a["source"]=="input";
    auto mask=a["mask"].get<uint16_t> ();
    require ((a["mode"]=="all" && mask==65535) || a["mode"]=="filter" ||
             (a["mode"]=="force" && mask && !(mask & (mask-1))),"invalid_midi_filter");
    ChannelMode mode=a["mode"]=="force" ? ForceChannel : a["mode"]=="filter" ? FilterChannels : AllChannels;
    auto old_mode=input ? t->get_capture_channel_mode () : t->get_playback_channel_mode ();
    auto old_mask=input ? t->get_capture_channel_mask () : t->get_playback_channel_mask ();
    if (mode==old_mode && mask==old_mask) return;
    auto id=t->id ();
    edit ({[this,id,input,mode,mask,old_mode,old_mask](double forward) {
        auto t=editable_midi_track (id);
        // Preserve the original mask even under AllChannels. An older
        // session can carry a dormant selection in this mode.
        auto target=forward ? mode : old_mode;
        auto channels=forward ? mask : old_mask;
        if (input) t->set_capture_channel_mode (target,channels);
        else t->set_playback_channel_mode (target,channels);
    },0,1},revision);
}
