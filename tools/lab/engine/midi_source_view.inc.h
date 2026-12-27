// SPDX-License-Identifier: GPL-3.0-or-later
// ROLL-10. Deliberately separate source coordinates from the snapshot's
// clip-relative coordinates. Never expand a region just to inspect it.
static bool midi_lane_type (uint32_t t) {
    return t == MidiCCAutomation || t == MidiPitchBenderAutomation ||
           t == MidiChannelPressureAutomation || t == MidiNotePressureAutomation;
}

Json source_view (std::shared_ptr<MidiRegion> const& clip) const {
    using namespace Temporal;
    auto model = clip->model ();
    require (bool (model), "missing_source");
    auto data = clip->midi_source ();
    int64_t start = clip->position ().beats ().to_ticks ();
    int64_t first = clip->start ().beats ().to_ticks ();
    int64_t last = first + clip->length ().beats ().to_ticks ();
    int64_t duration = std::max<int64_t> (last, data->length ().beats ().to_ticks ());
    auto notes = Json::array (), events = Json::array ();
    {
        auto lock = model->read_lock ();
        auto count = [&] () { require (notes.size () + events.size () < 49999, "music_limit"); };
        for (auto const& n : model->notes ()) {
            count ();
            int64_t tick = n->time ().to_ticks (), len = n->length ().to_ticks ();
            require (tick >= 0 && tick <= 1000000000 && len >= 0 && len <= 1000000000, "clip_bounds");
            duration = std::max (duration, tick+len);
            notes.push_back ({tick,n->note (),len,n->velocity (),n->channel (),n->off_velocity ()});
        }
        auto event = [&] (int64_t tick, char const* kind, int number, int value, int channel) {
            count ();
            require (tick >= 0 && tick <= 1000000000, "clip_bounds");
            duration = std::max (duration, tick+1);
            events.push_back ({tick,kind,number,value,channel});
        };
        for (auto const& item : model->controls ()) {
            auto type = item.first.type ();
            if (!item.second->list () || !midi_lane_type (type)) continue;
            auto kind = type == MidiCCAutomation ? "cc" : type == MidiPitchBenderAutomation ? "pitch"
                      : type == MidiNotePressureAutomation ? "poly" : "pressure";
            int number = type == MidiCCAutomation || type == MidiNotePressureAutomation ? int (item.first.id ()) : -1;
            for (auto const* p : item.second->list ()->events ())
                event (p->when.beats ().to_ticks (), kind, number, int (p->value), item.first.channel ());
        }
        for (auto const& patch : model->patch_changes ())
            event (patch->time ().to_ticks (), "program", patch->bank_msb ()*128 + patch->bank_lsb (), patch->program (), patch->channel ());
        for (auto const& sysex : model->sysexes ())
            event (sysex->time ().to_ticks (), "sysex", -1, sysex->size (), -1);
    }
    std::sort (notes.begin (), notes.end ());
    std::sort (events.begin (), events.end ());
    int64_t origin = start-first;
    int64_t limit = timepos_t (session.current_end_sample ()).beats ().to_ticks () - origin;
    return {{"clip",clip->id ().to_s ()},{"source",data->id ().to_s ()},{"start",start},
            {"bounds",{first,last}},{"duration",duration},
            {"allowed",{std::max<int64_t> (0,-origin),std::min (limit,duration)}},
            {"notes",std::move (notes)},{"events",std::move (events)}};
}

Json midi_source_query (Json const& a) const {
    require (stopped () && !capture && !audition && !armed () && requested_scene < 0, "stop_first");
    require (a.contains ("clip") && a["clip"].is_string ());
    std::shared_ptr<MidiRegion> clip;
    midi_regions ([&] (auto, auto r) {
        if (a["clip"] == r->id ().to_s ()) {
            require (!clip, "shared_playlist");
            clip = r;
        }
    });
    require (bool (clip), "missing_source");
    return source_view (clip);
}
