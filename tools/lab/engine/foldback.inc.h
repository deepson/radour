// SPDX-License-Identifier: GPL-2.0-or-later
// MIX-06. Foldback sends are hidden processors, not AUX inserts.
// See gtk2_ardour/foldback_strip.cc and libs/ardour/route.cc:
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/route.cc#L3873
using CueSend=std::shared_ptr<InternalSend>;
CueSend cue_send (Strip const& r,Strip const& target) const {
    auto s=std::dynamic_pointer_cast<InternalSend> (r->internal_send_for (target));
    return s && s->is_foldback () ? s : nullptr;
}
std::vector<CueSend> cue_sends (Strip const& r) const {
    std::vector<CueSend> result;
    r->foreach_processor ([&] (std::weak_ptr<Processor> const& p) {
        auto s=std::dynamic_pointer_cast<InternalSend> (p.lock ());
        if (s && s->is_foldback () && s->target_route ()) result.push_back (s);
    });
    return result;
}
std::shared_ptr<AutomationControl> cue_pan (CueSend const& s) const {
    if (!s || !s->is_foldback ()) return {};
    auto p=s->panner_shell ();
    if (!p || p->bypassed () || p->is_linked_to_route () || !p->panner () || !p->pannable () ||
        !s->target_route () || s->target_route ()->n_inputs ().n_audio ()!=2) return {};
    return p->pannable ()->pan_azimuth_control;
}
Json cue_snapshot (Strip const& r) const {
    auto a=Json::array ();
    for (auto const& s:cue_sends (r)) {
        auto gain=s->gain_control ();
        auto pan=cue_pan (s);
        a.push_back ({{"id",s->id ().to_s ()},{"enabled",s->enabled ()},{"target",s->target_route ()->id ().to_s ()},
            {"post",!s->get_pre_fader ()},{"gain",gain->get_value ()},{"max",gain->upper ()},{"writable",writable (gain)},
            {"pan",pan && writable (pan) ? Json (pan->get_value ()) : Json (nullptr)}});
    }
    return a;
}
struct CueState {
    Strip route;
    std::string id;
    std::shared_ptr<XMLNode> state;
    bool post;
};
void change_cue_send (CueState& item,Strip const& dest,int placement) {
    auto const& r=item.route;
    auto s=cue_send (r,dest);
    if (s) {
        require (s->id ().to_s ()==item.id,"unknown_send");
        item.state.reset (&s->get_state ());
        require (!r->remove_processor (s),"remove_failed");
        s.reset ();
    }
    if (placement<0) return;
    if (!item.state) {
        require (r->add_foldback_send (dest,placement)!=-1,"cannot_add_send");
        s=cue_send (r,dest);
        require (bool (s),"cannot_add_send");
        item.id=s->id ().to_s ();
    } else {
        {
            PBD::Mutex::Lock lock (session.engine ().process_lock ());
            s=std::make_shared<InternalSend> (session,r->pannable (),r->mute_master (),r,Strip (),Delivery::Foldback,true);
        }
        s->set_owner (r.get ());
        require (!s->set_state (*item.state,PBD::Stateful::current_state_version) && s->id ().to_s ()==item.id &&
                 s->target_route ()==dest && s->is_foldback (),"send_state");
        s->set_pre_fader (!placement);
        auto before=r->before_processor_for_placement (placement ? PostFader : PreFader);
        require (r->add_processor (s,before)==0,"incompatible_pins");
    }
}
void assign_foldback (Strip const& dest,Json const& a,uint64_t& revision) {
    require (dest->is_foldbackbus () && a.contains ("tracks") && a["tracks"].is_array () &&
             a["tracks"].size ()<=32 && !a["tracks"].empty () && a.contains ("mode") &&
             (a["mode"]=="pre" || a["mode"]=="post" || a["mode"]=="remove"),"invalid_bus");
    int const placement=a["mode"]=="remove" ? -1 : int (a["mode"]=="post");
    std::set<std::string> ids;
    for (auto const& id:a["tracks"]) require (id.is_string () && ids.insert (id.get<std::string> ()).second,"unknown_route");
    std::vector<CueState> list;
    auto all=session.get_routes ();
    for (auto const& r:*all) {
        if (!ids.erase (r->id ().to_s ())) continue;
        require (!frozen_track (r),"frozen_track");
        require (r->can_solo () && !r->is_singleton () && !r->is_foldbackbus () && r->pannable () &&
                 r->n_outputs ().n_audio () && r->n_outputs ().n_audio ()<=2,"invalid_sender");
        auto s=cue_send (r,dest);
        if (placement>=0) require (!dest->feeds (r) && (s || !r->internal_send_for (dest)),"feedback_loop");
        if ((!s && placement<0) || (s && int (!s->get_pre_fader ())==placement)) continue;
        list.push_back ({r,s ? s->id ().to_s () : "",{},s && !s->get_pre_fader ()});
    }
    require (ids.empty (),"unknown_route");
    if (list.empty ()) return;
    // Keep an explicit old placement. First-time creation needs the new
    // processor ID on subsequent redos, but undo must still remove it.
    std::vector<int> old;
    for (auto const& item:list) old.push_back (item.id.empty () ? -1 : int (item.post));
    edit ({[this,dest,list,old,placement] (double forward) mutable {
        require (stopped () && !capture && !armed () && requested_scene<0,"stop_first");
        await_track_cycle ();
        for (size_t i=0;i<list.size ();++i) {
            auto const& item=list[i];
            auto s=cue_send (item.route,dest);
            int const from=forward ? old[i] : placement;
            require (from<0 ? !item.route->internal_send_for (dest) :
                     s && s->id ().to_s ()==item.id && int (!s->get_pre_fader ())==from,"unknown_send");
            if ((forward ? placement : old[i])>=0) require (!dest->feeds (item.route),"feedback_loop");
        }
        size_t i=0;
        try {
            for (;i<list.size ();++i) change_cue_send (list[i],dest,forward ? placement : old[i]);
        } catch (...) {
            for (size_t j=i+1;j>0;--j) {
                size_t k=j-1;
                int const was=forward ? old[k] : placement;
                auto s=cue_send (list[k].route,dest);
                if (s ? int (!s->get_pre_fader ())!=was : was>=0)
                    change_cue_send (list[k],dest,was);
            }
            throw;
        }
        await_graph ();
        session.set_dirty ();
    },0,1},revision);
}
void set_cue_mix (Strip const& dest,Json const& a,uint64_t& revision) {
    require (dest->is_foldbackbus () && a.contains ("mode") &&
             (a["mode"]=="unity" || a["mode"]=="silent" || a["mode"]=="copy"),"invalid_bus");
    struct Fader { Strip r; double from,to; };
    std::vector<Fader> entries;
    auto all=session.get_routes ();
    for (auto const& r:*all) {
        auto s=cue_send (r,dest);
        if (!s) continue;
        auto gain=s->gain_control ();
        double next=a["mode"]=="copy" ? r->gain_control ()->get_value () : double (a["mode"]=="unity");
        require (writable (gain) && next>=gain->lower () && next<=gain->upper (),"protected_control");
        if (next!=gain->get_value ()) entries.push_back ({r,gain->get_value (),next});
    }
    if (entries.empty ()) return;
    edit ({[this,dest,entries] (double forward) {
        for (auto const& item:entries) {
            auto s=cue_send (item.r,dest);
            require (s && writable (s->gain_control ()),"unknown_send");
        }
        for (auto const& item:entries) cue_send (item.r,dest)->gain_control ()->set_value (forward ? item.to : item.from,PBD::Controllable::NoGroup);
        session.set_dirty ();
    },0,1},revision);
}

