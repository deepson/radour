// SPDX-License-Identifier: GPL-2.0-or-later
// MIX-07. Native Control Room signal path. Session creates the Listen
// deliveries, MonitorProcessor and master connections. Never process the mix
// in the UI or adjust the master to simulate monitor gain.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/session.cc#L1194
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/monitor_processor.cc#L285

std::shared_ptr<MonitorProcessor> room_processor () const {
    auto r=session.monitor_out ();
    require (r && r->n_inputs ().n_audio ()==2 && r->n_outputs ().n_audio ()==2 &&
             r->monitor_control () && r->gain_control (),"stereo_monitor_required");
    return r->monitor_control ();
}
Json room_snapshot () const {
    auto r=session.monitor_out ();
    if (!r) return nullptr;
    auto p=room_processor ();
    Json lines=Json::array ();
    for (unsigned c=0;c<2;++c) lines.push_back ({{"cut",p->cut (c)},{"dim",p->dimmed (c)},
        {"invert",p->inverted (c)},{"solo",p->soloed (c)}});
    bool const listen=Config->get_solo_control_is_listen_control ();
    return {{"cut",p->cut_all ()},{"dim",p->dim_all ()},{"mono",p->mono ()},{"channels",lines},
        {"background",Config->get_solo_mute_gain ()},{"gain",r->gain_control ()->get_value ()},{"writable",manual_gain (r->gain_control ()) && !r->gain_control ()->slaved ()},
        {"max",r->gain_control ()->upper ()},{"attenuation",p->dim_level_control ()->get_value ()},
        {"boost",p->solo_boost_control ()->get_value ()},
        {"listen",!listen ? "sip" : Config->get_listen_position ()==AfterFaderListen ? "afl" : "pfl"}};
}
// As in gtk2_ardour/monitor_section.cc these settings belong to
// RCConfiguration. In a private engine they last until this process exits.
void listen_mode (std::string const& mode) {
    room_processor ();
    require (mode=="sip" || mode=="afl" || mode=="pfl","invalid_monitor");
    // Ardour clears every active Solo on a mode change. Refuse rather
    // than losing the original set on undo.
    require (!session.soloing () && !session.listening (),"solo_active");
    Config->set_solo_control_is_listen_control (mode!="sip");
    if (mode!="sip") Config->set_listen_position (mode=="afl" ? AfterFaderListen : PreFaderListen);
}
void restore_room (Json const& a) {
    listen_mode (a.at ("listen").get<std::string> ());
    auto p=room_processor ();
    auto mode=PBD::Controllable::NoGroup;
    p->dim_level_control ()->set_value (a.at ("attenuation").get<double> (),mode);
    p->solo_boost_control ()->set_value (a.at ("boost").get<double> (),mode);
    session.monitor_out ()->gain_control ()->set_value (a.at ("gain").get<double> (),mode);
    p->set_cut_all (a.at ("cut").get<bool> ());
    p->set_dim_all (a.at ("dim").get<bool> ());
    p->set_mono (a.at ("mono").get<bool> ());
    for (unsigned c=0;c<2;++c) {
        auto const& ch=a.at ("channels").at (c);
        p->set_cut (c,ch.at ("cut").get<bool> ());
        p->set_dim (c,ch.at ("dim").get<bool> ());
        p->set_polarity (c,ch.at ("invert").get<bool> ());
        p->set_solo (c,ch.at ("solo").get<bool> ());
    }
}
void room_topology (bool on, Json const& state) {
    require (stopped () && !armed () && !capture && requested_scene<0,"stop_first");
    require (!session.soloing () && !session.listening (),"solo_active");
    require (bool (session.monitor_out ())!=on,"invalid_monitor");
    auto available=pairs (physical (false));
    require (std::find (available.begin (),available.end (),output)!=available.end (),"no_output");
    {
        auto r=on ? session.master_out () : session.monitor_out ();
        // Toggling a native monitor replaces the whole downstream route.
        // Never lose a custom patch, a plugin or an automation curve here.
        for (unsigned c=0;c<2;++c) {
            std::vector<std::string> wired;
            auto port=r->output ()->audio (c);
            port->get_connections (wired);
            require (wired.size ()==1 && port->connected_to (output[c]),"custom_monitor");
        }
        if (!on) {
            auto g=r->gain_control ();
            require (manual_gain (g) && !g->slaved () && (!g->alist () || g->alist ()->empty ()),"protected_gain");
            for (unsigned c=0;c<2;++c) {
                auto source=session.master_out ()->output ()->audio (c);
                auto input=r->input ()->audio (c);
                auto aud=session.the_auditioner ();
                auto preview=aud ? aud->output ()->audio (c) : nullptr;
                std::vector<std::string> from, to;
                source->get_connections (to);
                input->get_connections (from);
                require (to.size ()==1 && source->connected_to (input.get ()) &&
                         from.size ()==1u+unsigned (preview && preview->connected_to (input.get ())),"custom_monitor");
            }
            for (auto const& p : visible_chain (r)) require (p==r->amp () || p==r->peak_meter (),"custom_monitor");
            r->foreach_processor ([] (std::weak_ptr<Processor> const& wp) {
                auto p=wp.lock ();
                require (!std::dynamic_pointer_cast<PluginInsert> (p) && !std::dynamic_pointer_cast<Send> (p),"custom_monitor");
            });
        }
    }
    struct ManualOutputs {
        bool previous=Config->get_auto_connect_standard_busses ();
        ManualOutputs () { Config->set_auto_connect_standard_busses (false); }
        ~ManualOutputs () { Config->set_auto_connect_standard_busses (previous); }
    } manual;
    // With auto-connect disabled the Auditioner may still have zero
    // ports. setup_route_monitor_sends holds the process mutex while
    // Auditioner::connect calls IO::add_port, which would take it again.
    // Allocate the same stereo pair upfront, without connecting hardware.
    if (auto aud=session.the_auditioner (); aud && !aud->n_outputs ().n_audio ()) {
        PBD::Mutex::Lock lock (session.engine ().process_lock ());
        require (!aud->output ()->ensure_io (ChanCount (DataType::AUDIO,2),false),"monitor_ports");
    }
    auto previous=room_snapshot ();
    auto dirty=session.dirty ();
    try {
        Config->set_use_monitor_bus (on);
        require (bool (session.monitor_out ())==on,"monitor_creation_failed");
        if (on && !state.is_null ()) restore_room (state);
        attach_master ();
        await_graph ();
    } catch (...) {
        // A JACK port may vanish between inspecting the graph and
        // connecting it. Never mark a partly installed change as undoable.
        Config->set_use_monitor_bus (!on);
        if (!on && session.monitor_out ()) restore_room (previous);
        attach_master ();
        await_graph ();
        if (!dirty) session.set_clean ();
        throw;
    }
    session.set_dirty ();
}
void room_edit (Json const& a,uint64_t& revision) {
    auto const op=a.at ("op").get<std::string> ();
    if (op=="console.room_listen") {
        require (a.contains ("mode") && a["mode"].is_string ());
        room_processor ();
        auto const before=room_snapshot ().at ("listen").get<std::string> ();
        auto const after=a["mode"].get<std::string> ();
        if (before!=after) edit ({[this,before,after](double v){listen_mode (v ? after : before);},0.,1.},revision);
        return;
    }
    if (op=="console.room") {
        require (a.contains ("enabled") && a.at ("enabled").is_boolean ());
        auto old=room_snapshot ();
        edit ({[this,old](double v){room_topology (v!=0.,old);},double (!old.is_null ()),double (a["enabled"].get<bool> ())}, revision);
        return;
    }
    room_processor ();
    require (a.contains ("control") && a["control"].is_string ());
    auto const name=a["control"].get<std::string> ();
    if (op=="console.room_switch") {
        require (a.contains ("channel") && a["channel"].is_number_unsigned () &&
                 a["channel"].get<uint64_t> ()<=2 && a.contains ("enabled") && a["enabled"].is_boolean ());
        auto ch=a["channel"].get<unsigned> ();
        auto snap=room_snapshot ();
        auto const& bank=ch ? snap.at ("channels").at (ch-1) : snap;
        require (bank.contains (name) && bank.at (name).is_boolean () && name!="writable","invalid_monitor");
        edit ({[this,name,ch](double v) {
            auto m=room_processor ();
            bool on=v!=0.;
            if (!ch) {
                if (name=="cut") m->set_cut_all (on);
                else if (name=="dim") m->set_dim_all (on);
                else m->set_mono (on);
            } else {
                if (name=="cut") m->set_cut (ch-1,on);
                else if (name=="dim") m->set_dim (ch-1,on);
                else if (name=="solo") m->set_solo (ch-1,on);
                else m->set_polarity (ch-1,on);
            }
            session.set_dirty ();
        },double (bank.at (name).get<bool> ()),double (a["enabled"].get<bool> ())},revision);
        return;
    }
    require (op=="console.room_level" && a.contains ("value") && a["value"].is_number ());
    auto target=[this,name]() -> std::shared_ptr<PBD::Controllable> {
        auto m=room_processor ();
        if (name=="gain") {
            auto g=session.monitor_out ()->gain_control ();
            require (manual_gain (g) && !g->slaved (),"protected_gain");
            return g;
        }
        if (name=="background") return session.solo_cut_control ();
        if (name=="boost") return m->solo_boost_control ();
        require (name=="attenuation","invalid_monitor");
        return m->dim_level_control ();
    };
    double next=a["value"].get<double> ();
    auto ctl=target ();
    if (name=="background") require (next>=0. && next<=1.,"invalid_level");
    require (std::isfinite (next) && next>=ctl->lower ()-1e-8 && next<=ctl->upper ()+1e-7,"invalid_level");
    edit ({[this,target,name](double v) {
        target ()->set_value (v,PBD::Controllable::NoGroup);
        if (name!="background") session.set_dirty ();
    },ctl->get_value (),std::clamp (next,ctl->lower (),ctl->upper ())},revision);
}
