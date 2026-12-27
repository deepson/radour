// SPDX-License-Identifier: GPL-3.0-or-later
// IO-07. Stereo JACK delivery, separate from a strip's main connections
// and from self-destructing detector sends. See ProcessorBox::choose_send.
std::shared_ptr<Send> stereo_send (Proc const& p) const {
    auto s=std::dynamic_pointer_cast<Send> (p);
    return s && s->role ()==Delivery::Send && !s->remove_on_disconnect () &&
           s->output () && s->output ()->n_ports ()==ChanCount (DataType::AUDIO,2) ? s : nullptr;
}

Json processor_ports (Proc const& s,std::shared_ptr<IO> const& io,bool input) const {
    auto width=io->n_ports ().n_audio ();
    auto linked=Json::array (), saved=Json::array ();
    for (uint32_t i=0;i<width;++i) {
        std::vector<std::string> connections;
        io->audio (i)->get_connections (connections);
        for (auto const& name:connections)
            if (!session.engine ().port_is_mine (name) && g_utf8_validate (name.c_str (),name.size (),nullptr))
                linked.push_back ({i,name});
    }
    if (auto hints=s->extra_xml (port_hints_node)) for (auto item:hints->children ("Hint")) {
        uint32_t i=0;
        auto name=attr (*item,"name");
        bool in=false,midi=false;
        if (item->get_property ("input",in) && in==input && item->get_property ("midi",midi) && !midi &&
            item->get_property ("channel",i) && i<width && !name.empty () && name.size ()<=1024 &&
            saved.size ()<256 && !io->audio (i)->connected_to (name))
            saved.push_back ({i,name});
    }
    return {{"connected",linked},{"remembered",saved}};
}

// Removing the last IO reference only queues the backend unregistration.
// An immediate Undo recreates the exact same JACK names. Serialize with
// Session::auto_connect_thread_run just as session teardown does. This
// is only reached on the control worker with the transport stopped.
void settle_removed_io () {
    auto& engine=session.engine ();
    PBD::Mutex::Lock lock (engine.process_lock ());
    engine.clear_pending_port_deletions ();
}

void external_history (Strip const& r,bool post,std::string id,uint64_t& revision) {
    bool adding=id.empty ();
    if (adding) require (visible_chain (r).size ()<128,"insert_limit");
    edit ({[this,r,post,id,index=0,xml=std::shared_ptr<XMLNode> ()](double on) mutable {
        require (stopped () && graph_editable (),"stop_first");
        if (!on) {
            auto chain=visible_chain (r);
            auto it=std::find_if (chain.begin (),chain.end (),[&](Proc const& p){return p->id ().to_s ()==id;});
            require (it!=chain.end () && stereo_send (*it),"unknown_send");
            auto s=stereo_send (*it);
            // Real hardware is never patched as a side effect of Undo.
            require (!s->output ()->connected (),"send_connected");
            index=std::distance (chain.begin (),it);
            xml.reset (&s->get_state ());
            detach_hardware (*xml);
            require (!r->remove_processor (s),"remove_failed");
        } else {
            auto inputs=r->amp ()->input_streams ();
            require (!r->n_inputs ().n_midi () && !inputs.n_midi () &&
                     inputs.n_audio ()>=1 && inputs.n_audio ()<=2,"invalid_sender");
            std::shared_ptr<Send> s;
            if (xml) settle_removed_io ();
            bool clean=!session.dirty ();
            try {
                {
                    PBD::Mutex::Lock lock (session.engine ().process_lock ());
                    s=std::make_shared<Send> (session,r->pannable (),r->mute_master (),Delivery::Send,bool (xml));
                    if (!xml) {
                        require (!s->output ()->ensure_io (ChanCount (DataType::AUDIO,2),false),"invalid_port");
                        id=s->id ().to_s ();
                    }
                }
                if (xml) {
                    s->set_owner (r.get ());
                    require (!s->set_state (*xml,PBD::Stateful::current_state_version) && s->id ().to_s ()==id,"send_state");
                } else {
                    s->gain_control ()->set_value (0.,PBD::Controllable::NoGroup);
                }
                require (stereo_send (s) && !s->output ()->connected (),"send_state");
                require (!(xml ? r->add_processor_by_index (s,index,nullptr,false) :
                    r->add_processor (s,post ? PostFader : PreFader)),"cannot_add_send");
            } catch (AudioEngine::PortRegistrationFailure const&) {
                if (clean) session.set_clean ();
                throw Rejected {"port_unavailable"};
            } catch (...) {
                if (clean) session.set_clean ();
                throw;
            }
        }
        await_graph ();
        session.set_dirty ();
    },double (!adding),double (adding)},revision);
}
