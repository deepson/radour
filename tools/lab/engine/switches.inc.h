// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-02. Keyboard scopes and momentary gestures follow RouteUI::mute_press
// and solo_press, with explicit sets of routes and a reversible owner edit.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/route_ui.cc#L490-L786
void scoped_switch (Strip const& focus, Json const& a, bool enabled, uint64_t& revision) {
    require (a.contains ("control") && (a["control"]=="solo" || a["control"]=="mute") &&
        a.contains ("scope") && a["scope"].is_string () && a.contains ("routes") &&
        a["routes"].is_array () && a["routes"].size ()<=256,"switch_scope");
    bool solo=a["control"]=="solo";
    auto scope=a["scope"].get<std::string> ();
    bool exclusive=scope=="exclusive", all=scope=="all" || exclusive;
    require (!exclusive || (solo && enabled && focus->can_solo () && !focus->is_safe ()),"protected_solo");
    require (scope=="selection" || a["routes"].empty (),"switch_scope");
    require (!solo || all || (focus->can_solo () && !focus->is_safe ()),"solo_safe");
    std::set<std::string> targets;
    if (scope=="selection") {
        for (auto const& id:a["routes"]) {
            require (id.is_string () && targets.insert (id.get<std::string> ()).second,"unknown_route");
        }
        require (targets.count (focus->id ().to_s ()),"unknown_route");
    } else if (!all) {
        require (scope=="normal" || scope=="inverse" || scope=="single","switch_scope");
        auto link=focus->route_group ();
        bool linked=link && link->is_active () && (solo ? link->is_solo () : link->is_mute ());
        if (link && scope!="single" && linked!=(scope=="inverse")) {
            for (auto const& r:*link->route_list ()) targets.insert (r->id ().to_s ());
        } else targets.insert (focus->id ().to_s ());
    }
    struct SwitchValue { Strip route; bool old, to; };
    std::vector<SwitchValue> changes;
    auto read=[solo] (Strip const& r) {
        return solo ? r->solo_control ()->self_soloed () : r->mute_control ()->muted_by_self ();
    };
    auto routes=session.get_routes ();
    for (auto const& r:*routes) {
        if (r->is_monitor () || r->is_auditioner () || (all && r->is_singleton ())) continue;
        if (!all && !targets.erase (r->id ().to_s ())) continue;
        if (solo && (!r->can_solo () || r->is_safe ())) {
            require (all || scope=="normal" || scope=="inverse","solo_safe");
            continue;
        }
        bool target=exclusive ? r==focus : enabled;
        bool old=read (r);
        if (old!=target) changes.push_back ({r,old,target});
    }
    require (targets.empty (),"unknown_route");
    if (changes.empty ()) return;
    edit ({[this,changes,read,solo] (double forward) {
        auto on=std::make_shared<AutomationControlList> ();
        auto off=std::make_shared<AutomationControlList> ();
        for (auto const& change:changes) {
            auto r=change.route;
            std::shared_ptr<AutomationControl> c;
            if (solo) {
                require (r->can_solo () && !r->is_safe (),"solo_safe");
                c=r->solo_control ();
            } else c=r->mute_control ();
            require (manual_control (c) && !c->automation_playback () && !c->automation_write (),"protected_group_control");
            auto target=forward ? change.to : change.old;
            if (target!=read (r)) (target ? on : off)->push_back (c);
        }
        if (!off->empty ()) session.set_controls (off,0.,PBD::Controllable::NoGroup);
        if (!on->empty ()) session.set_controls (on,1.,PBD::Controllable::NoGroup);
        owner.await ([&] {
            for (auto const& c:changes) if (read(c.route)!=(forward?c.to:c.old)) return false;
            return true;
        },"switch timeout");
        session.set_dirty ();
    },0,1},revision);
}
void mute_point (Strip const& r,Json const& a,bool enabled,uint64_t& revision) {
    static const std::map<std::string,uint32_t> bits={
        {"pre",MuteMaster::PreFader},{"post",MuteMaster::PostFader},{"listen",MuteMaster::Listen},
        {"main",MuteMaster::Main},{"surround",MuteMaster::SurroundSend}};
    auto mute=r->mute_control ();
    require (a.contains ("point") && a["point"].is_string () && mute,"invalid_mute_point");
    auto bit=bits.find (a["point"].get<std::string> ());
    require (bit!=bits.end (),"invalid_mute_point");
    auto before=uint32_t (mute->mute_points ());
    auto after=enabled ? before|bit->second : before&~bit->second;
    edit ({[this,mute] (double target) {
        mute->set_mute_points (MuteMaster::MutePoint (uint32_t (target)));
        session.set_dirty ();
    },double (before),double (after)},revision);
}

// REC-04. MonitorChoice is a pair of independent bits. MonitorState has the
// same two bits shifted one place; never persist the automatic lamp state.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/route_ui.cc#L868-L953
unsigned monitor_lamps (Strip const& r) const {
    auto state=r->monitoring_state ();
    return (state & MonitoringInput ? 1u : 0u) | (state & MonitoringDisk ? 2u : 0u);
}

void monitor_choice (Strip const& focus,Json const& a,uint64_t& revision) {
    require (std::dynamic_pointer_cast<Track> (focus) && a.contains ("choice") && a["choice"].is_number_integer () &&
        a["choice"]>=0 && a["choice"]<=3 && a.contains ("scope") && a["scope"].is_string () &&
        a.contains ("routes") && a["routes"].is_array () && a["routes"].size ()<=256,"invalid_monitor");
    auto choice=a["choice"].get<unsigned> ();
    auto scope=a["scope"].get<std::string> ();
    bool all=scope=="all";
    std::set<std::string> targets;
    if (scope=="selection") {
        for (auto const& id:a["routes"]) {
            require (id.is_string () && targets.insert (id.get<std::string> ()).second,"unknown_route");
        }
        require (targets.count (focus->id ().to_s ()),"unknown_route");
    } else {
        require (a["routes"].empty () && (all || scope=="normal" || scope=="inverse" || scope=="single"),"invalid_monitor");
        auto link=focus->route_group ();
        bool linked=link && link->is_active () && link->is_monitoring ();
        if (!all && link && scope!="single" && linked!=(scope=="inverse")) {
            for (auto const& r:*link->route_list ())
                if (std::dynamic_pointer_cast<Track> (r)) targets.insert (r->id ().to_s ());
        } else if (!all) targets.insert (focus->id ().to_s ());
    }
    std::vector<std::pair<std::shared_ptr<MonitorControl>,unsigned>> changes;
    auto routes=session.get_tracks ();
    for (auto const& t:*routes) {
        if (!all && !targets.erase (t->id ().to_s ())) continue;
        auto monitor=t->monitoring_control ();
        require (monitor && writable (monitor),"protected_monitor");
        auto before=unsigned (monitor->monitoring_choice ());
        require (before<=3,"invalid_monitor");
        if (before!=choice) changes.emplace_back (monitor,before);
    }
    require (targets.empty (),"unknown_route");
    if (changes.empty ()) return;
    edit ({[this,changes,choice] (double forward) {
        require (!capture && !armed (),"record_armed");
        std::array<std::shared_ptr<AutomationControlList>,4> sets;
        for (auto const& c:changes) {
            require (writable (c.first),"protected_monitor");
            auto& target=sets[forward ? choice : c.second];
            if (!target) target=std::make_shared<AutomationControlList> ();
            target->push_back (c.first);
        }
        for (unsigned i=0;i<sets.size ();++i)
            if (sets[i]) session.set_controls (sets[i],i,PBD::Controllable::NoGroup);
        owner.await ([&] {
            for (auto const& c:changes)
                if (unsigned (c.first->monitoring_choice ())!=(forward ? choice : c.second)) return false;
            return true;
        },"monitor timeout");
        session.set_dirty ();
    },0,1},revision);
}
