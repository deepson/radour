// SPDX-License-Identifier: GPL-3.0-or-later
// REG-06. Native region processors belong to AudioRegion, never to the strip.
// Reference: https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/region_editor.cc#L619-L650
// The stopped session owner handles all commands. Removal drops references.
// Always resolve by stable id across undo, playlist and property restores.
using RegionSlot = std::shared_ptr<RegionFxPlugin>;

Json region_slots (AudioClip const& r) const {
    Json slots=Json::array ();
    for (size_t i=0;i<r->n_region_fx ();++i) {
        auto slot=r->nth_plugin (i);
        require (slot && slot->plugin (),"missing_plugin");
        auto plug=slot->plugin ();
        auto uri=plug->unique_id ();
        require (plug->get_info ()->type==ARDOUR::LV2 && admitted_insert (uri),"unsupported_plugin");
        slots.push_back ({{"id",slot->id ().to_s ()},{"uri",uri},{"name",plug->name ()},{"kind","region_fx"},
            {"inputs",r->n_channels ()},{"outputs",r->n_channels ()},{"enabled",true},
            {"controls",strip_controls (slot)}});
    }
    return slots;
}

static RegionSlot region_processor (AudioClip const& r, std::string const& id) {
    for (size_t i=0;i<r->n_region_fx ();++i) {
        auto slot=r->nth_plugin (i);
        if (slot && slot->id ().to_s ()==id) return slot;
    }
    throw Rejected {"unknown_effect"};
}

void edit_region_fx (Json const& a, uint64_t& revision, AudioClip const& r) {
    require (!sampling && !r->whole_file (),"locked_region");
    auto n=r->n_region_fx ();
    if (a["op"]=="clip.fx_fade") {
        require (a.contains ("before") && a["before"].is_boolean ());
        edit ({[this,r] (double v) {
            r->set_fade_before_fx (v!=0);
            session.set_dirty ();
        },double (r->fade_before_fx ()),double (a["before"].get<bool> ())},revision);
        return;
    }
    auto op=a.at ("op").get<std::string> ();
    bool add=op=="clip.fx_insert";
    RegionSlot fx;
    size_t index=n;
    if (add) {
        require (n<16 && r->n_channels ()>0 && r->n_channels ()<=32,"insert_limit");
        auto uri=a.value ("uri","");
        require (admitted_insert (uri) && uri.find ("/lv2/sc_")==std::string::npos,"unsupported_plugin");
        auto plug=find_plugin (session,uri,LV2);
        require (plug && plug->unique_id ()==uri,"missing_plugin");
        fx=std::make_shared<RegionFxPlugin> (session,r->time_domain (),plug);
    } else {
        fx=region_processor (r,a.value ("slot",""));
        for (index=0;index<n && r->nth_plugin (index)!=fx;++index) {}
    }
    auto id=fx->id ().to_s ();
    if (op.rfind ("clip.fx_curve_",0)==0) {
        auto action=op.substr (std::string ("clip.fx_curve_").size ());
        require (action=="point" || action=="step" || action=="draw" || action=="remove" ||
                 action=="mode" || action=="range","unknown_op");
        auto cmd=a;
        cmd["op"]="console.curve_"+action;
        return edit_fx_lane (cmd,{},{},revision,r,fx);
    }
    if (op=="clip.fx_values" || op=="clip.fx_parameter") {
        PortSettings before,after;
        if (op=="clip.fx_parameter") {
            require (a.contains ("index") && a["index"].is_number_unsigned () && fx->plugin () &&
                     a["index"]<fx->plugin ()->parameter_count () && a.contains ("value") && a["value"].is_number ());
            uint32_t port=a["index"];
            auto c=insert_control (fx,port);
            double u=a["value"];
            require (c && std::isfinite (u) && u>=0. && u<=1.);
            validate_ports (fx,{{"indices",{port}},{"values",{c->interface_to_internal (u)}}},before,after);
        } else {
            validate_ports (fx,a,before,after);
        }
        if (before==after) return;
        edit ({[this,r,id,before,after] (double forward) {
            auto slot=region_processor (r,id);
            auto const& ports=forward ? after : before;
            for (auto const& p:ports) require (writable (insert_control (slot,p.first)),"protected_control");
            for (auto const& p:ports) insert_control (slot,p.first)->set_value (p.second,PBD::Controllable::NoGroup);
            session.set_dirty ();
        },0,1},revision);
    } else if (op=="clip.fx_move") {
        require (a.contains ("target") && a["target"].is_number_unsigned () && a["target"]<n,"invalid_target");
        auto at=a["target"].get<size_t> ();
        if (at==index) return;
        edit ({[r,id,index,at,n] (double forward) {
            auto slot=region_processor (r,id);
            require (r->n_region_fx ()==n,"unknown_effect");
            Region::RegionFxList order;
            for (size_t i=0;i<n;++i) {
                auto p=r->nth_plugin (i);
                if (p!=slot) order.push_back (p);
            }
            order.insert (std::next (order.begin (),forward ? at : index),slot);
            r->reorder_plugins (order);
        },0,1},revision);
    } else {
        require (add || op=="clip.fx_remove","unknown_op");
        edit ({[this,r,id,add,index,fresh=add ? fx : RegionSlot{},state=std::shared_ptr<XMLNode>{}] (double forward) mutable {
            if (bool (forward)==add) {
                require (index<=r->n_region_fx (),"invalid_target");
                RegionSlot slot=std::move (fresh);
                if (!slot) {
                    slot=std::make_shared<RegionFxPlugin> (session,r->time_domain ());
                    require (state && !slot->set_state (*state,CURRENT_SESSION_FILE_VERSION) &&
                        slot->plugin () && slot->id ().to_s ()==id,"missing_plugin");
                }
                auto successor=index<r->n_region_fx () ? r->nth_plugin (index) : RegionSlot{};
                RegionCurves lines;
                // add_plugin initializes the lists even on Undo.
                if (state) lines.collect (slot,0,0);
                require (r->add_plugin (slot,successor),"plugin_channels");
                lines.apply ();
            } else {
                auto slot=region_processor (r,id);
                state.reset (&slot->get_state ());
                require (r->remove_plugin (slot),"unknown_effect");
            }
        },0,1},revision);
    }
}
