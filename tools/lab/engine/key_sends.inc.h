// Native pre-fader sidechain send. As in PluginPinWidget::add_send_from,
// all audio channels of the delivery feed one detector port. Never detach
// unrelated connections. Resolve the current port again on every redo.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/plugin_pin_dialog.cc#L1823
std::shared_ptr<Send> key_send (Proc const& p) const {
    auto s=std::dynamic_pointer_cast<Send> (p);
    return s && s->role ()==Delivery::Send && s->remove_on_disconnect () && s->output () ? s : nullptr;
}

Change key_change (Strip const& source, Strip const& dest, std::string slot, uint32_t input, std::string id, bool mix=false) {
    require (!frozen_track (source),"frozen_track");
    require (!source->is_singleton () && !source->is_foldbackbus () && source!=dest,"invalid_sender");
    bool adding=id.empty ();
    return {[this,source,dest,slot,input,id,mix,xml=std::shared_ptr<XMLNode> (),index=0](double on) mutable {
        require (stopped () && requested_scene<0 && !capture,"stop_first");
        auto fx=pin_target (dest,slot);
        require (fx->has_sidechain () && input<fx->sidechain_input_ports ().n_audio (),"invalid_port");
        auto port=fx->sidechain_input ()->audio (input);
        if (on) {
            require (!dest->feeds (source),"feedback_loop");
            // The one-click command still needs a free input. A manually
            // selected second send can share a detector with other key
            // sends but must not silently double the same source.
            if (port->connected () && !xml) {
                require (mix,"occupied_sidechain");
                std::vector<std::string> actual;
                port->get_connections (actual);
                auto routes=session.get_routes ();
                size_t covered=0;
                for (auto const& route:*routes) for (auto const& p:visible_chain (route)) {
                    auto key=key_send (p);
                    if (!key || !key->output ()->connected_to (port->name ())) continue;
                    require (route!=source,"duplicate_key");
                    auto io=key->output ();
                    for (uint32_t j=0;j<io->n_ports ().n_audio ();++j)
                        if (io->audio (j)->connected_to (port.get ())) ++covered;
                }
                require (covered && covered==actual.size (),"occupied_sidechain");
            } else if (mix && !xml) throw Rejected {"patch_conflict"};
            auto outs=source->amp ()->input_streams ();
            require (outs.n_audio ()>0 && outs.n_audio ()<=128,"invalid_sender");
            std::shared_ptr<Send> s;
            {
                PBD::Mutex::Lock lock (session.engine ().process_lock ());
                s=std::make_shared<Send> (session,source->pannable (),source->mute_master (),Delivery::Send,bool (xml));
            }
            if (xml) {
                s->set_owner (source.get ());
                require (!s->set_state (*xml,PBD::Stateful::current_state_version) && s->id ().to_s ()==id,"send_state");
            } else {
                PBD::Mutex::Lock lock (session.engine ().process_lock ());
                s->output ()->ensure_io (outs,false);
                id=s->id ().to_s ();
                s->output ()->set_pretty_name ("SC "+source->name ());
            }
            auto io=s->output ();
            require (io && io->n_ports ().n_audio ()==outs.n_audio (),"invalid_port");
            for (uint32_t j=0;j<outs.n_audio ();++j) {
                auto src=io->audio (j);
                require (src->connected_to (port.get ()) || !io->connect (src,port->name ()),"patch_failed");
            }
            s->set_remove_on_disconnect (true);
            require (!(xml ? source->add_processor_by_index (s,index,nullptr,false) : source->add_processor (s,PreFader)),"cannot_add_send");
        } else {
            auto chain=visible_chain (source);
            auto it=std::find_if (chain.begin (),chain.end (),[&](auto const& p){return p->id ().to_s ()==id;});
            require (it!=chain.end () && key_send (*it),"unknown_send");
            auto s=key_send (*it);
            require (s->output ()->connected_to (port->name ()),"invalid_port");
            // Refuse to drop sends which have acquired another destination.
            for (uint32_t j=0;j<s->output ()->n_ports ().n_audio ();++j) {
                auto src=s->output ()->audio (j);
                std::vector<std::string> connections;
                src->get_connections (connections);
                require (connections.size ()==1 && src->connected_to (port.get ()),"protected_sidechain");
            }
            index=std::distance (chain.begin (),it);
            xml.reset (&s->get_state ());
            s->set_remove_on_disconnect (false);
            if (source->remove_processor (s)) {
                s->set_remove_on_disconnect (true);
                throw Rejected {"remove_failed"};
            }
        }
        await_graph ();
        session.set_dirty ();
    },double (!adding),double (adding)};
}

void key_history (Strip const& source, Strip const& dest, std::string slot, uint32_t input,
                  std::string id, uint64_t& revision, bool mix=false) {
    edit (key_change (source,dest,slot,input,id,mix),revision);
}

// One explicit pre-fader key send to each physical detector input. Use the
// existing single-port delivery and retain each identity, level and order on
// undo. No implicit DSP settings, re-patching or replacing an occupied port.
void pin_key (Strip const& source, Strip const& dest, Insert const& fx, uint64_t& revision) {
    auto slot=fx->id ().to_s ();
    auto pins=fx->sidechain_input_pins ();
    require (pins.n_audio ()>=1 && pins.n_audio ()<=2 && !pins.n_midi () &&
             !fx->custom_cfg () && fx->get_count ()==1,"incompatible_pins");
    std::vector<Change> sends;
    for (uint32_t i=0;i<pins.n_audio ();++i)
        sends.push_back (key_change (source,dest,slot,i,{}));
    PinState previous (fx);
    edit ({[this,source,dest,slot,previous,pins,sends=std::move (sends)] (double add) mutable {
        require (!capture && stopped () && requested_scene<0,"stop_first");
        auto target=pin_target (dest,slot);
        require (!target->custom_cfg () && target->get_count ()==1 &&
                 pins==target->sidechain_input_pins (),"incompatible_pins");
        if (add) {
            require (!dest->feeds (source),"feedback_loop");
            require (!target->has_sidechain () || !target->sidechain_input ()->connected (),"occupied_sidechain");
        }
        PinState original (target);
        size_t done=0;
        auto& changes=sends;
        auto step=[&](size_t i)->Change& { return changes[add ? i : changes.size ()-1-i]; };
        try {
            if (add) {
                set_sc (dest,target,true);
                require (target->sidechain_input_ports ()==pins,"incompatible_pins");
                // An automatic port can still be manually disconnected. Do
                // not build an inaudible send or overwrite custom mapping.
                for (uint32_t i=0;i<target->natural_input_streams ().n_audio ();++i) {
                    if (!target->plugin ()->describe_io_port (DataType::AUDIO,true,i).is_sidechain) continue;
                    bool valid=false;
                    auto ch=target->input_map (0).get (DataType::AUDIO,i,&valid);
                    require (valid && ch>=target->input_streams ().n_audio () &&
                             ch<target->internal_streams ().n_audio (),"incompatible_pins");
                }
            }
            for (;done<changes.size ();++done) step (done).apply (add);
            if (!add) restore_pins (dest,target,previous);
        } catch (...) {
            while (done) step (--done).apply (!add);
            restore_pins (dest,target,original);
            throw;
        }
        await_graph ();
        session.set_dirty ();
    },0,1},revision);
}

void remove_key (Strip const& source, std::shared_ptr<Send> const& s, uint64_t& revision) {
    auto routes=session.get_routes ();
    for (auto const& r : *routes) {
        for (auto const& p : visible_chain (r)) {
            auto fx=std::dynamic_pointer_cast<PluginInsert> (p);
            if (!pin_capable (fx) || !fx->has_sidechain ()) continue;
            for (uint32_t i=0;i<fx->sidechain_input_ports ().n_audio ();++i)
                if (s->output ()->connected_to (fx->sidechain_input ()->audio (i)->name ()))
                    return key_history (source,r,fx->id ().to_s (),i,s->id ().to_s (),revision);
        }
    }
    throw Rejected {"unknown_send"};
}
