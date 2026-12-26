// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-04. Group properties and membership are Ardour session data. Editing
// them does not create an audio bus, change a playlist or arm an input.
using Link = std::shared_ptr<RouteGroup>;
using LinkXml = std::shared_ptr<XMLNode>;
Link lookup_group (std::string const& id) const {
    for (auto const& g : session.route_groups ()) if (g->id ().to_s ()==id) return g;
    return {};
}
Json route_links () const {
    Json items=Json::array ();
    for (auto const& g : session.route_groups ()) {
        Json ids=Json::array ();
        for (auto const& r : *g->route_list ()) ids.push_back (r->id ().to_s ());
        std::sort (ids.begin (),ids.end ());
        items.push_back ({{"id",g->id ().to_s ()},{"name",g->name ()},{"tracks",ids},
            {"rgb",g->rgba ()>>8},{"active",g->is_active ()},{"gain",g->is_gain ()},
            {"relative",g->is_relative ()},{"mute",g->is_mute ()},{"solo",g->is_solo ()},
            {"select",g->is_select ()},{"color",g->is_color ()},
            {"protected",g->has_subgroup () || g->has_control_master () || g->empty ()}});
    }
    std::sort (items.begin (),items.end (),[] (Json const& a, Json const& b){return a["id"]<b["id"];});
    return items;
}

void apply_links (std::string const& id, LinkXml const& state) {
    auto g=lookup_group (id);
    if (!state) {
        require (g && !g->has_subgroup () && !g->has_control_master (), "protected_group");
        session.remove_route_group (g);
        require (!lookup_group (id), "group_not_removed");
    } else {
        std::string name, routes;
        require (state->get_property ("name",name) && state->get_property ("routes",routes));
        std::set<std::string> keep;
        std::istringstream input (routes);
        std::string key;
        while (input >> key) {
            auto r=session.route_by_id (PBD::ID (key));
            require (r && (!r->route_group () || r->route_group ()==g), "group_conflict");
            keep.insert (key);
        }
        auto named=session.route_group_by_name (name);
        require (!keep.empty () && (!named || named==g), "group_conflict");
        bool create=!g;
        if (create) g=session.new_route_group (name);
        // Add new members first. Removing the last one would destroy the group.
        require (g && !g->set_state (*state,PBD::Stateful::current_state_version), "group_state");
        if (create) session.add_route_group (g);
        RouteList members=*g->route_list ();
        for (auto const& r : members) if (!keep.count (r->id ().to_s ())) g->remove (r);
        require (g->size ()==keep.size () && g->id ().to_s ()==id, "group_state");
    }
    session.set_dirty ();
}

void change_links (Json const& a, uint64_t& revision) {
    require (!capture && requested_scene<0 && a.contains ("group") && a["group"].is_string (), "protected_group");
    auto id=a["group"].get<std::string> ();
    auto g=lookup_group (id);
    require (id.empty () || bool (g), "unknown_group");
    require (!g || (!g->empty () && !g->has_subgroup () && !g->has_control_master ()), "protected_group");
    LinkXml old, next;
    if (g) old.reset (&g->get_state ());
    if (a["op"]=="console.ungroup") {
        require (g && stopped (), "stop_first");
    } else {
        require (a.contains ("name") && a["name"].is_string () && a.contains ("rgb") &&
                 a["rgb"].is_number_unsigned () && a["rgb"]<=16777215 &&
                 a.contains ("tracks") && a["tracks"].is_array () && !a["tracks"].empty () && a["tracks"].size ()<=256);
        std::string const name=a["name"].get<std::string> ();
        auto other=session.route_group_by_name (name);
        require (valid_channel_name (name) && (!other || g==other), "invalid_group_name");
        std::set<std::string> ids;
        for (auto const& k : a["tracks"]) require (k.is_string () && ids.insert (k.get<std::string> ()).second);
        std::string routes;
        bool membership_change=!g || g->size ()!=ids.size ();
        auto all=session.get_routes ();
        for (auto const& r : *all) if (ids.erase (r->id ().to_s ())) {
            require (!r->is_master () && !r->is_auditioner () && !r->is_monitor () &&
                     (!r->route_group () || r->route_group ()==g), "group_conflict");
            if (r->route_group ()!=g) membership_change=true;
            routes+=r->id ().to_s ()+" ";
        }
        require (ids.empty (), "unknown_route");
        require (!membership_change || stopped (), "stop_first");
        if (!g) {
            g=session.new_route_group (name);
            id=g->id ().to_s ();
        }
        next.reset (&g->get_state ());
        if (!old) {
            for (auto const* key : {"recenable","monitoring","route-active","sursend_enable"}) next->set_property (key,false);
        }
        next->set_property ("name",name);
        next->set_property ("rgba",(a["rgb"].get<uint32_t> ()<<8)|255u);
        next->set_property ("routes",routes);
        for (auto const* key : {"active","relative","gain","mute","solo","select","color"}) {
            require (a.contains (key) && a[key].is_boolean ());
            next->set_property (key,a[key].get<bool> ());
        }
    }
    edit ({[this,id,old,next] (double v) {apply_links (id,v?next:old);},0,1},revision);
}

// Preserve each member's exact pre-drag gain. The primary control drives
// GainControlGroup for every audible sample, including the native limits.
// Absolute groups cannot be undone by moving only the origin back.
using Gains = std::vector<std::pair<std::shared_ptr<GainControl>,double>>;
Gains gesture_gains;
void channel_gain (Strip const& r, double value, uint64_t& revision) {
    require (!frozen_fader (r),"frozen_track");
    auto g=r->gain_control ();
    auto link=r->route_group ();
    value=fader_target (g,value);
    if (!link || !link->is_active () || !link->is_gain ()) {
        edit ({[this,g] (double v) { apply (g,v); },g->get_value (),value},revision);
        return;
    }
    Gains base;
    for (auto const& member : *link->route_list ()) {
        require (!frozen_fader (member),"frozen_track");
        auto c=member->gain_control ();
        require (manual_gain (c) && !c->automation_playback () && !c->automation_write (), "protected_group_gain");
        base.emplace_back (c,c->get_value ());
    }
    if (audition) {
        require (base.size ()==gesture_gains.size (), "group_conflict");
        for (size_t i=0;i<base.size ();++i) require (base[i].first==gesture_gains[i].first, "group_conflict");
        base=gesture_gains;
    } else if (sampling) {
        gesture_gains=base;
    }
    auto first = std::find_if (base.begin (),base.end (),[&] (auto const& p) {return p.first==g;});
    require (first!=base.end (), "unknown_route");
    auto start=first->second;
    edit ({[this,g,base,value,result=Gains ()] (double v) mutable {
        for (auto const& p : base) require (manual_gain (p.first) && !p.first->automation_playback () &&
            !p.first->automation_write (), "protected_group_gain");
        if (!v || !result.empty ()) {
            for (auto const& p : (v ? result : base)) apply (p.first,p.second);
        } else {
            g->set_value (value,PBD::Controllable::UseGroup);
            for (auto const& p : base) result.emplace_back (p.first,p.first->get_value ());
            session.set_dirty ();
        }
    },0,(!sampling && start==value) ? 0. : 1.},revision);
    if (!sampling) gesture_gains.clear ();
}

bool linked_switch (Strip const& r, bool solo, bool enabled, uint64_t& revision) {
    auto link=r->route_group ();
    if (!link || !link->is_active () || !(solo?link->is_solo ():link->is_mute ())) return false;
    std::vector<std::pair<Strip,bool>> old;
    auto read=[solo] (Strip const& row) {
        return solo ? row->solo_control ()->self_soloed () : row->mute_control ()->muted_by_self ();
    };
    for (auto const& row : *link->route_list ()) old.emplace_back (row,read(row));
    if (std::all_of (old.begin (),old.end (),[&] (auto const& i) {return i.second==enabled;})) return true;
    edit ({[this,old,enabled,read,solo] (double v) {
        auto on=std::make_shared<AutomationControlList> ();
        auto off=std::make_shared<AutomationControlList> ();
        for (auto const& p : old) {
            auto row=p.first;
            std::shared_ptr<AutomationControl> c;
            if (solo) {
                require (row->can_solo () && !row->is_safe (), "solo_safe");
                c=row->solo_control ();
            } else c=row->mute_control ();
            require (manual_control (c) && !c->automation_playback () && !c->automation_write (), "protected_group_control");
            auto target=v ? enabled : p.second;
            if (target!=read (row)) (target ? on : off)->push_back (c);
        }
        session.set_controls (off,0.,PBD::Controllable::NoGroup);
        session.set_controls (on,1.,PBD::Controllable::NoGroup);
        owner.await ([&] {
            for (auto const& p : old) if (read(p.first)!=(v?enabled:p.second)) return false;
            return true;
        },"group switch timeout");
        session.set_dirty ();
    },0,1},revision);
    return true;
}
