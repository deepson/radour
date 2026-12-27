// SPDX-License-Identifier: GPL-3.0-or-later
// MPE member channels carry one voice at a time. Bind events to the
// half-open interval of a note, never by pitch alone or by nearest onset.
// Keep the original native control lists and their interpolation settings.
using MpeRow = std::array<int64_t,6>;
struct MpeLane {
    using Points = std::map<int64_t,double>;
    Points before, after;
    AutomationList::InterpolationStyle previous = AutomationList::Discrete;
    AutomationList::InterpolationStyle requested = AutomationList::Discrete;
};
using MpeChanges = std::map<Evoral::Parameter,MpeLane>;

struct MpeSpans {
    struct Span { int64_t end, pitch; size_t index; };
    std::array<std::map<int64_t,Span>,16> voices;
    Span const* overlap (int64_t ch, int64_t from, int64_t end) const {
        auto const& v = voices[ch];
        auto i = v.lower_bound (end);
        if (i == v.begin ()) return nullptr;
        auto const& span = std::prev (i)->second;
        return span.end > from ? &span : nullptr;
    }
    void add (MpeRow const& r, size_t index, int master) {
        require (r[4] != master, "mpe_master");
        int64_t end = r[0] + r[2];
        require (!overlap (r[4], r[0], end), "mpe_polyphony");
        voices[r[4]].emplace (r[0], Span {end, r[1], index});
    }
};

// Called under the same model read lock as the note conflict checks.
// Include invisible tails, neighbouring phrases and linked source regions.
MpeChanges plan_mpe (std::shared_ptr<MidiRegion> const& clip, int64_t offset, int64_t length,
                     std::vector<MpeRow> const& src, std::vector<MpeRow> const& dst,
                     bool copy, int master) {
    auto model = clip->model ();
    MpeSpans before, after;
    for (size_t i = 0; i < src.size (); ++i) {
        require (src[i][0]+src[i][2] <= length, "outside_clip");
        before.add (src[i], i, master);
    }
    for (size_t i = 0; i < dst.size (); ++i) after.add (dst[i], i, master);
    for (auto const& n : model->notes ()) {
        auto ch = n->channel ();
        int64_t start = n->time ().to_ticks ()-offset, end = start+n->length ().to_ticks ();
        auto s = before.overlap (ch, start, end);
        if (s) {
            auto const& old = src[s->index];
            require (old[0] == start && old[1] == n->note () && s->end == end &&
                     old[3] == n->velocity () && old[5] == n->off_velocity (), "mpe_polyphony");
        }
        if (!s || copy) require (!after.overlap (ch, start, end), "mpe_occupied");
    }

    MpeChanges changes;
    for (auto const& [param,control] : model->controls ()) {
        auto type = param.type ();
        bool poly = type == MidiNotePressureAutomation;
        if (!poly && type != MidiPitchBenderAutomation && type != MidiChannelPressureAutomation &&
            !(type == MidiCCAutomation && param.id () == 74)) continue;
        auto ch = param.channel ();
        if (ch >= 16 || !control->list () || (before.voices[ch].empty () && after.voices[ch].empty ())) continue;
        for (auto const& point : control->list ()->events ()) {
            int64_t absolute = point->when.beats ().to_ticks (), tick = absolute-offset;
            auto s = before.overlap (ch, tick, tick+1);
            auto d = after.overlap (ch, tick, tick+1);
            bool selected = s && (!poly || s->pitch == param.id ());
            if (d && (!poly || d->pitch == param.id ())) require (selected && !copy, "mpe_occupied");
            if (!selected) continue;
            if (!copy) require (changes[param].before.emplace (absolute,point->value).second, "ambiguous_cc");
            if (dst.empty ()) continue;
            auto const& old = src[s->index];
            auto const& out = dst[s->index];
            // All operands are validated MIDI ticks (<= 1e9). Flooring
            // keeps the last point inside the new half-open interval.
            int64_t t = offset+out[0]+(tick-old[0])*out[2]/old[2];
            Evoral::Parameter target (type, out[4], poly ? out[1] : param.id ());
            auto& lane = changes[target];
            auto style = control->list ()->interpolation ();
            if (lane.after.empty ()) {
                lane.previous = clip->midi_source ()->interpolation_of (target);
                lane.requested = style;
                if (style != lane.previous) {
                    auto current = model->control (target, false);
                    require (!current || !current->list () || current->list ()->empty (), "mpe_interpolation");
                }
            }
            require (style == lane.requested, "mpe_interpolation");
            require (lane.after.emplace (t,point->value).second, "mpe_resolution");
        }
    }
    return changes;
}

// Preflight the entire delta before publishing any lane. Do not feed an
// empty list to editor_add: it would synthesize an anchor at tick zero.
// The NoteDiffCommand issues ContentsChanged after both parts are ready.
void apply_mpe (std::shared_ptr<MidiModel> const& model, std::shared_ptr<MidiSource> const& source,
                MpeChanges const& changes, bool forward) {
    if (changes.empty ()) return;
    auto lock = model->edit_lock ();
    using List = Evoral::ControlList;
    std::vector<std::pair<std::shared_ptr<List>,std::shared_ptr<List>>> ready;
    for (auto const& [param,change] : changes) {
        if (change.before == change.after) continue;
        auto const& drop = forward ? change.before : change.after;
        auto const& add = forward ? change.after : change.before;
        auto ctl = model->control (param, false);
        auto current = ctl ? ctl->list () : nullptr;
        auto next = add;
        size_t found = 0;
        if (current) for (auto const& point : current->events ()) {
            auto tick = point->when.beats ().to_ticks ();
            auto i = drop.find (tick);
            if (i == drop.end ()) {
                require (next.emplace (tick,point->value).second, "mpe_occupied");
            } else {
                require (i->second == point->value, "note_conflict");
                ++found;
            }
        }
        require (found == drop.size (), "note_conflict");
        if (!current) current = model->control (param, true)->list ();
        auto prepared = std::make_shared<List> (param, current->descriptor (), *current);
        for (auto const& [tick,value] : next)
            prepared->fast_simple_add (Temporal::timepos_t::from_ticks (tick), value);
        ready.emplace_back (current, prepared);
    }
    for (auto const& [list,points] : ready) list->copy_events (*points);
    // Source interpolation notifies the model synchronously. Release
    // both model and source locks before changing the playback style.
    lock.reset ();
    for (auto const& [param,change] : changes) {
        if (change.previous != change.requested)
            source->set_interpolation_of (param, forward ? change.requested : change.previous);
    }
}
