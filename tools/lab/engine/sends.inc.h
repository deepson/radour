// SPDX-License-Identifier: GPL-2.0-or-later
// Native Aux and sidechain deliveries. Keep main connections untouched.
// Route::add_aux_send and Route::set_processor_state in libs/ardour/route.cc
// define construction and restoration. Re-resolve by ID across XML recreation.
#include "external_sends.inc.h"
using Aux = std::shared_ptr<InternalSend>;

Aux aux (Proc const& p) const {
    auto s = std::dynamic_pointer_cast<InternalSend> (p);
    return s && s->role () == Delivery::Aux && s->target_route () ? s : nullptr;
}

std::shared_ptr<Send> editable_send (Proc const& p) const {
    if (auto s=aux (p)) return s;
    if (auto s=stereo_send (p)) return s;
    return key_send (p);
}
// IO-07. Never write a linked panner from a send. That control is
// the route's main pan. Key sends are detector feeds and have no pan UI.
std::shared_ptr<AutomationControl> aux_azimuth (std::shared_ptr<Send> const& s) const {
    auto internal=aux (s);
    if ((!internal && !stereo_send (s)) ||
        (internal && internal->target_route ()->n_inputs ().n_audio ()!=2) ||
        !s->input_streams ().n_audio () || s->input_streams ().n_audio ()>2 ||
        !s->has_panner ()) return {};
    auto shell=s->panner_shell ();
    if (!shell || shell->bypassed () || !shell->pannable ()) return {};
    return shell->pannable ()->pan_azimuth_control;
}
std::shared_ptr<AutomationControl> send_azimuth (std::shared_ptr<Send> const& s) const {
    if (s->is_foldback ()) return cue_pan (std::dynamic_pointer_cast<InternalSend> (s));
    if (s->panner_linked_to_route ()) return {};
    return aux_azimuth (s);
}
Json aux_snapshot (Proc const& p) const {
    auto s = editable_send (p);
    if (!s) return nullptr;
    auto c = s->gain_control ();
    auto external=stereo_send (p);
    auto target=aux (p) ? aux (p)->target_route ()->id ().to_s () : (external ? "JACK:" : "SC:")+s->id ().to_s ();
    Json result={{"target",target}, {"gain",c->get_value ()},
                 {"max",c->upper ()}, {"writable",writable (c)}};
    if (external) result["jack"]=processor_ports (external,external->output (),false);
    if (auto pan=aux_azimuth (s)) {
        bool linked=s->panner_linked_to_route ();
        result["panning"]={{"linked",linked},{"position",pan->get_value ()},
                           {"writable",!linked && writable (pan)}};
    }
    return result;
}

std::shared_ptr<Send> find_aux (Strip const& r, std::string const& id) const {
    for (auto const& p : visible_chain (r))
        if (p->id ().to_s () == id && editable_send (p)) return editable_send (p);
    for (auto const& s:cue_sends (r)) if (s->id ().to_s ()==id) return s;
    throw Rejected {"unknown_send"};
}

// Rebuild the InternalSend instead of retaining a detached object. A
// Route::DropReferences notification clears its source pointer on undo.
void restore_aux (Strip const& r, Strip const& dest, std::string const& id, XMLNode const& xml, int index) {
    Aux s;
    {
        PBD::Mutex::Lock lock (session.engine ().process_lock ());
        s = std::make_shared<InternalSend> (session,r->pannable (),r->mute_master (),r,Strip (),Delivery::Aux,true);
    }
    s->set_owner (r.get ());
    require (!s->set_state (xml,PBD::Stateful::current_state_version) &&
             s->id ().to_s () == id && s->target_route () == dest, "send_state");
    require (!r->add_processor_by_index (s,index,nullptr,false), "incompatible_pins");
}

void aux_history (Strip const& r, Strip const& dest, bool post, std::string id, uint64_t& revision) {
    bool adding = id.empty ();
    edit ({[this,r,dest,post,id,xml=std::shared_ptr<XMLNode> (),index=0] (double v) mutable {
        require (stopped () && requested_scene < 0 && !capture, "stop_first");
        if (v) {
            require (r != dest && !dest->feeds (r), "feedback_loop");
            require (!r->internal_send_for (dest), "duplicate_send");
            if (!xml) {
                session.add_internal_send (dest,r->before_processor_for_placement (post ? PostFader : PreFader),r);
                auto s = aux (r->internal_send_for (dest));
                require (bool (s), "cannot_add_send");
                id = s->id ().to_s ();
            } else {
                restore_aux (r,dest,id,*xml,index);
            }
        } else {
            auto s = find_aux (r,id);
            auto chain = visible_chain (r);
            index = std::distance (chain.begin (),std::find (chain.begin (),chain.end (),s));
            xml.reset (&s->get_state ());
            require (!r->remove_processor (s), "remove_failed");
        }
        await_graph ();
        session.set_dirty ();
    },double (!adding),double (adding)},revision);
}

void edit_aux (Strip const& r, Json const& a, uint64_t& revision) {
    require (!r->is_singleton () && !r->is_foldbackbus () && r->n_outputs ().n_audio (), "invalid_sender");
    if (a["op"]=="console.send_external") {
        require (a.contains ("post") && a["post"].is_boolean (),"invalid_sender");
        return external_history (r,a["post"],{},revision);
    }
    if (a["op"] == "console.send") {
        require (a.contains ("target") && a["target"].is_string () && a.contains ("post") && a["post"].is_boolean ());
        Strip dest;
        auto routes = session.get_routes ();
        for (auto const& row : *routes) if (a["target"] == row->id ().to_s ()) dest = row;
        require (dest && !dest->is_singleton () && !dest->is_auditioner () && !dest->is_foldbackbus () &&
                 !std::dynamic_pointer_cast<Track> (dest) && dest->n_inputs ().n_audio (), "invalid_bus");
        return aux_history (r,dest,a["post"].get<bool> (),{},revision);
    }
    require (a.contains ("slot") && a["slot"].is_string ());
    auto id = a["slot"].get<std::string> ();
    auto s = find_aux (r,id);
    if (a["op"]=="console.send_link") {
        require (stopped () && graph_editable (),"stop_first");
        require (aux_azimuth (s) && a.contains ("enabled") && a["enabled"].is_boolean (),"protected_control");
        edit ({[this,r,id](double v) {
            require (stopped () && graph_editable (),"stop_first");
            auto target=find_aux (r,id);
            require (bool (aux_azimuth (target)),"protected_control");
            auto previous=target->panner_linked_to_route ();
            target->set_panner_linked_to_route (bool (v));
            if (target->panner_linked_to_route ()!=bool (v) || !aux_azimuth (target)) {
                target->set_panner_linked_to_route (previous);
                throw Rejected {"protected_control"};
            }
            session.set_dirty ();
        },double (s->panner_linked_to_route ()),double (a["enabled"].get<bool> ())},revision);
        return;
    }
    if (a["op"]=="console.send_pan") {
        auto pan=send_azimuth (s);
        require (pan && writable (pan) && a.contains ("value") && a["value"].is_number (),"protected_control");
        edit ({[this,r,id] (double v) {
            auto c=send_azimuth (find_aux (r,id));
            require (c && writable (c) && std::isfinite (v) && v>=0 && v<=1,"protected_control");
            c->set_value (v,PBD::Controllable::NoGroup);
            session.set_dirty ();
        },pan->get_value (),a["value"].get<double> ()},revision);
        return;
    }
    require (!s->is_foldback () || a["op"]=="console.send_gain" || a["op"]=="console.send_enable","unknown_send");
    if (a["op"] == "console.send_gain") {
        require (a.contains ("value") && a["value"].is_number ());
        edit ({[this,r,id] (double v) {
            auto c = find_aux (r,id)->gain_control ();
            require (writable (c) && std::isfinite (v) && v >= c->lower () && v <= c->upper (), "protected_control");
            c->set_value (v,PBD::Controllable::NoGroup);
            session.set_dirty ();
        },s->gain_control ()->get_value (),a["value"].get<double> ()},revision);
    } else if (a["op"] == "console.send_enable") {
        require (a.contains ("enabled") && a["enabled"].is_boolean ());
        edit ({[this,r,id] (double v) {
            find_aux (r,id)->enable (v != 0);
            session.set_dirty ();
        },double (s->enabled ()),double (a["enabled"].get<bool> ())},revision);
    } else if (a["op"] == "console.send_remove") {
        if (key_send (s)) return remove_key (r,s,revision);
        if (stereo_send (s)) {
            // Drop this lookup before external_history waits for the graph.
            // Otherwise IO destruction only begins *after* the wait.
            s.reset ();
            return external_history (r,false,id,revision);
        }
        auto dest=aux (s)->target_route ();
        s.reset ();
        aux_history (r,dest,false,id,revision);
    } else if (a["op"] == "console.send_place") {
        require (stopped () && a.contains ("post") && a["post"].is_boolean (), "stop_first");
        auto chain = visible_chain (r);
        size_t from = std::distance (chain.begin (),std::find (chain.begin (),chain.end (),s));
        size_t amp = std::distance (chain.begin (),std::find (chain.begin (),chain.end (),r->amp ()));
        require (amp < chain.size (), "unknown_target");
        // Pre goes immediately before the fader. Post goes after the last processor.
        size_t to = a["post"].get<bool> () ? chain.size () - 1 : amp - (from < amp);
        place_effect (r,id,from,to,revision);
    } else {
        require (false);
    }
}
