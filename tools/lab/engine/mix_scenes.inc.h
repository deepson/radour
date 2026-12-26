// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-08. Persist the actual libardour MixerScene XML, not an array of
// fader positions. The launcher's clip triggers remain independent.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/session.cc#L8306-L8398
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/mixer_scene.cc#L60-L179
int mix_touched = 0;
using Mix = std::shared_ptr<MixerScene>;
using MixState = std::shared_ptr<XMLNode>;

Json mix_slots () const {
    Json slots = Json::array ();
    for (size_t j=0; j<8; ++j) {
        auto slot = session.nth_mixer_scene (j);
        bool has = slot && !slot->empty ();
        slots.push_back ({{"slot",j+1},{"stored",has},{"name",has ? slot->name () : ""},
                          {"last",has && mix_touched==int (j+1)}});
    }
    return slots;
}

PBD::ControllableSet mix_scope (std::set<std::string> const& ids) const {
    bool all = ids.empty ();
    auto pending = ids;
    PBD::ControllableSet controls;
    auto routes = session.get_routes ();
    for (auto const& route : *routes) {
        if (route->is_monitor () || route->is_auditioner ()) continue;
        if (!all && !pending.erase (route->id ().to_s ())) continue;
        require (!frozen_track (route),"frozen_track");
        route->automatables (controls);
    }
    require (pending.empty (), "unknown_route");
    // Never let a mixer recall arm a track or switch monitoring. Preserve
    // automation, slaved controls and the state of the recording engine.
    for (auto it=controls.begin (); it!=controls.end ();) {
        auto c = std::dynamic_pointer_cast<AutomationControl> (*it);
        if (!writable (c) || c->automation_playback () || c->automation_write () ||
            c->desc ().type == RecEnableAutomation || c->desc ().type == RecSafeAutomation ||
            c->desc ().type == MonitoringAutomation ||
            (c->flags () & PBD::Controllable::Flag (PBD::Controllable::HiddenControl | PBD::Controllable::MonitorControl))) {
            it=controls.erase (it);
        } else ++it;
    }
    require (!controls.empty (), "protected_control");
    return controls;
}

void mix_edit (Json const& a, uint64_t& revision) {
    require (!capture && requested_scene<0, "stop_first");
    require (a.contains ("slot") && a["slot"].is_number_unsigned () && a["slot"]>=1 && a["slot"]<=8, "mix_slot");
    auto index = a["slot"].get<int> () - 1;
    auto op = a["op"].get<std::string> ();
    bool store = op == "console.mix_store";
    bool rename = op == "console.mix_rename";
    bool clear = op == "console.mix_clear";
    bool recall = op == "console.mix_recall";
    require (store || rename || clear || recall, "unknown_op");
    std::string name;
    if (store || rename) {
        require (a.contains ("name") && a["name"].is_string (), "invalid_name");
        name=a["name"].get<std::string> ();
        require (name.size ()<=128 && name.find_first_not_of (" ")!=std::string::npos &&
                 g_utf8_validate (name.c_str (),name.size (),nullptr), "invalid_name");
        for (unsigned char c : name) require (c>=32 && c!=127, "invalid_name");
    }
    Mix slot = session.nth_mixer_scene (index, store);
    require (slot && (store || !slot->empty ()), "empty_mix");
    auto prior = mix_touched;
    if (recall) {
        require (a.contains ("routes") && a["routes"].is_array () && a["routes"].size ()<=256, "invalid_track");
        std::set<std::string> ids;
        for (auto const& item : a["routes"])
            require (item.is_string () && ids.insert (item.get<std::string> ()).second, "invalid_track");
        mix_scope (ids);
        auto old = std::make_shared<MixerScene> (session);
        bool clean = !session.dirty ();
        old->snapshot ();
        if (clean) session.set_clean ();
        edit ({[this,slot,old,ids,index,prior] (double forward) {
            auto controls = mix_scope (ids);
            (forward ? slot : old)->apply (controls);
            // RealTime controls (e.g. mute) post events. Wait on the
            // command owner before refreshing GPUI or saving a snapshot.
            auto mark = session.engine ().processed_samples ();
            auto block = session.get_block_size ();
            owner.await ([&] { return session.engine ().processed_samples () >= mark + 2*block; }, "scene timeout");
            mix_touched = forward ? index+1 : prior;
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (rename && name==slot->name ()) return;
    MixState old (&slot->get_state ());
    edit ({[this,slot,old,index,prior,clear,store,name,stored=MixState ()] (double forward) mutable {
        if (!forward) slot->set_state (*old,CURRENT_SESSION_FILE_VERSION);
        else if (clear) slot->clear ();
        else if (store) {
            if (stored) slot->set_state (*stored,CURRENT_SESSION_FILE_VERSION);
            else {
                slot->snapshot ();
                slot->set_name (name);
                stored.reset (&slot->get_state ());
            }
        } else slot->set_name (name);
        mix_touched = !forward ? prior : store ? index+1 : clear && prior==index+1 ? 0 : prior;
        session.set_dirty ();
    },0,1},revision);
}
