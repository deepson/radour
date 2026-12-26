// SPDX-License-Identifier: GPL-3.0-or-later
// Native transport adapters. Reference: Ardour 22ed8656c2533e325322ff11831448e5123e0d4b
// gtk2_ardour/editor_ops.cc#L2564 (play selection / play and return),
// gtk2_ardour/ardour_ui.cc#L1958 (toggle loop), libs/ardour/session_transport.cc.
// Session owns its special locations and their signal connections. Never keep
// a Location pointer across an undo: Locations::remove destroys the object.
Location* transport_location (bool loop) const {
    auto list = session.locations ();
    return loop ? list->auto_loop_location () : list->auto_punch_location ();
}

Json transport_marker (bool loop) const {
    auto l = transport_location (loop);
    if (!l) return nullptr;
    return {{"id", l->id ().to_s ()}, {"frame", l->start_sample ()}, {"end", l->end_sample ()},
            {"bbt",location_bbt (l->start_sample ())}, {"end_bbt",location_bbt (l->end_sample ())},
            {"name", l->name ()}, {"editable", !l->locked ()}, {"hidden", l->is_hidden ()}};
}

samplepos_t transport_pos (Json const& a, char const* key) const {
    require (a.contains (key) && a[key].is_number_integer () && a[key] >= 0 &&
             a[key] <= session.current_end_sample (), "location_bounds");
    return a[key].get<samplepos_t> ();
}

void set_transport_range (Json const& a, uint64_t& revision) {
    using Temporal::timepos_t;
    const bool loop = a["op"] == "transport.set_loop";
    const auto x = transport_pos (a,"start"), y = transport_pos (a,"end");
    require (y > x, "short_range");
    auto before = transport_location (loop);
    require (!before || !before->locked (), "protected_location");
    Location test (session, timepos_t (x), timepos_t (y), loop ? "Петля" : "Врезка",
                   loop ? Location::IsAutoLoop : Location::IsAutoPunch);
    require (test.end () > test.start () && test.length () >= Config->get_range_location_minimum (), "short_range");
    if (before) {
        auto id = before->id ();
        auto start = before->start (), end = before->end ();
        bool hidden = before->is_hidden ();
        edit ({[this, loop, id, start, end, hidden, x, y] (double v) {
            auto l = transport_location (loop);
            require (l && l->id () == id && !l->locked (), "protected_location");
            require (!l->set (v ? timepos_t (x) : start, v ? timepos_t (y) : end), "location_move");
            l->set_hidden (!v && hidden, this);
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    auto xml = std::shared_ptr<XMLNode> (&test.get_state ());
    auto id = test.id ();
    edit ({[this, loop, id, xml] (double insert) {
        auto loc = transport_location (loop);
        if (insert) {
            require (!loc && !session.locations ()->get_location_by_id (id), "duplicate_location");
            loc = new Location (session, *xml);
            session.locations ()->add (loc);
        } else {
            require (loc && loc->id () == id && !loc->locked (), "protected_location");
        }
        if (loop) session.set_auto_loop_location (insert ? loc : nullptr);
        else session.set_auto_punch_location (insert ? loc : nullptr);
        if (!insert) session.locations ()->remove (loc);
        session.set_dirty ();
    },0,1},revision);
}

Json transport_control (Json const& a) {
    require (a.is_object () && a.contains ("op") && a["op"].is_string () && !capture);
    auto op = a["op"];
    if (op == "transport.preroll") {
        require (a.contains ("lead") && a["lead"].is_string (),"invalid_lead");
        require (stopped () && !armed () && !audition && requested_scene<0 &&
                 !session.get_play_range () && !session.get_play_loop (),"linear_playback_required");
        auto here=session.transport_sample ();
        auto lead=lead_length (a["lead"].get<std::string> (),here);
        require (here-lead<session.current_end_sample (),"short_range");
        attach_master ();
        session.request_roll_at_and_return (here-lead,here);
        owner.await ([&] { return session.transport_rolling (); });
        return transport ();
    }
    if (op == "automation.pass_start") {
        begin_fader_pass (a);
        return transport ();
    }
    if (op == "automation.touch" || op == "automation.pass_end") throw Rejected {"no_fader_pass"};
    if (op == "transport.shuttle") {
        require (a.contains ("speed") && a["speed"].is_number ());
        const double speed = a["speed"].get<double> ();
        // Respect the minimum speed of Ardour's VMResampler. A stop is a
        // separate request, never SetTransportSpeed with a zero ratio.
        require (std::isfinite (speed) && std::abs (speed) <= 2.0 &&
                 (speed == 0. || std::abs (speed) >= .0625), "invalid_speed");
        if (speed == 0.) {
            stop ();
            return transport ();
        }
        require (!audition && requested_scene < 0 && !session.get_play_loop () &&
                 !session.get_play_range (), "linear_playback_required");
        if ((speed < 0 && session.transport_sample () <= 0) ||
            (speed > 0 && session.transport_sample () >= session.current_end_sample ())) {
            stop ();
            return transport ();
        }
        // Like ShuttleControl, change the running transport, never its default.
        if (!session.transport_state_rolling ()) attach_master ();
        auto now = session.engine ().processed_samples ();
        session.request_transport_speed (speed);
        if (!session.transport_state_rolling ()) session.request_roll ();
        // Direction changes can entail a disk seek. Allow asynchronous
        // convergence and report the *measured* rate even at the boundaries.
        owner.await ([&] {
            return std::abs (session.actual_speed () - speed) < 1e-6 ||
                   session.engine ().processed_samples () >= now + 6 * session.get_block_size ();
        });
        return transport ();
    }
    if (op == "transport.panic") {
        session.midi_panic ();
        return transport ();
    }
    if (op == "transport.metronome" || op == "transport.loop") {
        require (a.contains ("enabled") && a["enabled"].is_boolean ());
        bool on = a["enabled"].get<bool> ();
        if (op == "transport.metronome") {
            if (on) {
                attach_master ();
                connect_click ();
            }
            Config->set_clicking (on);
        } else if (session.get_play_loop () != on) {
            auto l = transport_location (true);
            require (l && (!on || (l->end_sample () <= session.current_end_sample () &&
                     l->end_sample () - l->start_sample () >= session.get_block_size ())), "loop_required");
            if (on) {
                if (!session.loop_is_possible ()) stop ();
                end_scene ();
                attach_master ();
            }
            session.request_play_loop (on, on);
            owner.await ([&] { return session.get_play_loop () == on && (!on || session.transport_rolling ()); });
        }
        return transport ();
    }
    bool range = op == "transport.play_range";
    require (range || op == "transport.play_from");
    auto x = transport_pos (a, range ? "start" : "frame");
    auto y = range ? transport_pos (a, "end") : session.current_end_sample ();
    require (y > x, "short_range");
    attach_master ();
    bool locate_only = !range && session.transport_rolling ();
    stop ();
    if (locate_only) {
        session.request_locate (x, false, MustStop);
        owner.await ([&] { return stopped () && session.transport_sample () == x; });
        return transport ();
    }
    auto now = session.engine ().processed_samples ();
    if (range) {
        std::list<TimelineRange> intervals;
        intervals.emplace_back (Temporal::timepos_t (x), Temporal::timepos_t (y), 0);
        session.request_play_range (&intervals, true);
    } else {
        session.request_roll_at_and_return (x, session.audible_sample ());
    }
    // A sub-block audition can finish before the next status poll.
    owner.await ([&] { return session.transport_rolling () ||
        (stopped () && session.engine ().processed_samples () >= now + 4 * session.get_block_size ()); });
    return transport ();
}
