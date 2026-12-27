// SPDX-License-Identifier: GPL-3.0-or-later
// IO-06. Native PortInsert, like ProcessorBox::choose_insert. Its JACK
// endpoints, enable and MTDM are local, explicit operations. Undo may
// restore a disconnected insert but must never recreate external wires.
using Loop = std::shared_ptr<PortInsert>;

Loop port_insert (Strip const& r,std::string const& id) const {
    for (auto const& p:visible_chain (r)) if (p->id ().to_s ()==id) {
        if (auto pi=std::dynamic_pointer_cast<PortInsert> (p)) return pi;
    }
    throw Rejected {"unknown_effect"};
}

Json insert_snapshot (Loop const& pi) const {
    if (!pi) return nullptr;
    auto ret=processor_ports (pi,pi->input (),true);
    auto send=processor_ports (pi,pi->output (),false);
    auto count=[](Json const& ports) {
        std::set<uint32_t> channels;
        for (auto const& item:ports.at ("connected")) channels.insert (item[0].get<uint32_t> ());
        return channels.size ();
    };
    return {{"width",pi->input ()->n_ports ().n_audio ()},{"returns",count (ret)},{"sends",count (send)},
            {"measured",pi->measured_latency ()},{"input",ret},{"output",send}};
}

void insert_loop_history (Strip const& r,bool post,std::string id,uint64_t& revision) {
    bool adding=id.empty ();
    if (adding) require (visible_chain (r).size ()<128,"insert_limit");
    edit ({[this,r,post,id,index=0,xml=std::shared_ptr<XMLNode> ()](double on) mutable {
        require (stopped () && graph_editable (),"stop_first");
        if (!on) {
            auto pi=port_insert (r,id);
            require (!pi->enabled () && !pi->input ()->connected () && !pi->output ()->connected (),"insert_connected");
            auto chain=visible_chain (r);
            index=std::distance (chain.begin (),std::find (chain.begin (),chain.end (),pi));
            xml.reset (&pi->get_state ());
            detach_hardware (*xml);
            require (!r->remove_processor (pi),"remove_failed");
        } else {
            auto width=r->amp ()->input_streams ();
            require (!r->is_singleton () && !r->is_foldbackbus () && !r->n_inputs ().n_midi () &&
                     !width.n_midi () && width.n_audio ()>=1 && width.n_audio ()<=2,"invalid_sender");
            if (xml) settle_removed_io ();
            bool clean=!session.dirty ();
            try {
                auto pi=std::make_shared<PortInsert> (session,r->pannable (),r->mute_master ());
                if (xml) {
                    pi->set_owner (r.get ());
                    require (!pi->set_state (*xml,PBD::Stateful::current_state_version) && pi->id ().to_s ()==id,
                             "insert_state");
                } else id=pi->id ().to_s ();
                require (!pi->input ()->connected () && !pi->output ()->connected (),"insert_connected");
                require (!(xml ? r->add_processor_by_index (pi,index,nullptr,false) :
                    r->add_processor (pi,post ? PostFader : PreFader,nullptr,false)),"cannot_add_effect");
                pi->enable (false);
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

// MTDM drives the first send channel, so refuse split sends and sums.
// Confirm the *same* external endpoints are still present afterwards.
using LoopWires=std::vector<std::string>;
LoopWires loop_wires (Loop const& pi) const {
    LoopWires result;
    auto width=pi->input ()->n_ports ();
    if (!width.n_audio () || width.n_audio ()>2 || width.n_midi () ||
        pi->output ()->n_ports ()!=width) return {};
    for (auto io:{pi->output (),pi->input ()}) {
        for (uint32_t i=0;i<width.n_audio ();++i) {
            LoopWires names;
            io->audio (i)->get_connections (names);
            if (names.size ()!=1 || session.engine ().port_is_mine (names[0])) return {};
            result.push_back (names[0]);
        }
    }
    return result;
}

void measure_loop (Loop const& pi) {
    auto endpoints=loop_wires (pi);
    require (!pi->enabled () && !armed () && !endpoints.empty (),"insert_wiring");
    auto previous=pi->measured_latency ();
    auto& mutex=session.engine ().process_lock ();
    {
        PBD::Mutex::Lock lock (mutex);
        pi->start_latency_detection ();
    }
    samplecnt_t measured=0;
    try {
        // Never block the audio thread waiting for the loop. Read MTDM
        // between process cycles and accept two consistent observations.
        samplecnt_t last=0;
        auto deadline=std::chrono::steady_clock::now ()+1800ms;
        while (std::chrono::steady_clock::now ()<deadline) {
            std::this_thread::sleep_for (80ms);
            owner.pump ();
            require (stopped () && loop_wires (pi)==endpoints,"insert_wiring");
            PBD::Mutex::Lock lock (mutex);
            auto m=pi->mtdm ();
            if (m->resolve ()!=0 || m->err ()>.2 || !std::isfinite (m->del ()) || m->del ()<=0) continue;
            auto next=samplecnt_t (std::llround (m->del ()));
            if (next==last && next>0) {
                measured=next;
                break;
            }
            last=next;
        }
        require (measured>0,"insert_measure");
    } catch (...) {
        PBD::Mutex::Lock lock (mutex);
        pi->stop_latency_detection ();
        pi->set_measured_latency (previous);
        throw;
    }
    {
        PBD::Mutex::Lock lock (mutex);
        pi->stop_latency_detection ();
        pi->unset_user_latency ();
        pi->set_measured_latency (measured);
    }
}

void edit_loop (Strip const& r,Json const& a,uint64_t& revision) {
    require (stopped () && graph_editable (),"stop_first");
    if (a["op"]=="console.port_insert") {
        require (a.contains ("post") && a["post"].is_boolean ());
        return insert_loop_history (r,a["post"],{},revision);
    }
    require (a.contains ("slot") && a["slot"].is_string ());
    auto id=a["slot"].get<std::string> ();
    if (a["op"]=="console.port_remove") return insert_loop_history (r,false,id,revision);
    auto pi=port_insert (r,id);
    require (live,"insert_wiring");
    if (a["op"]=="device.insert_measure") {
        measure_loop (pi);
    } else {
        require (a["op"]=="device.insert_enable" && a.contains ("enabled") && a["enabled"].is_boolean ());
        require (!a["enabled"].get<bool> () || !loop_wires (pi).empty (),"insert_wiring");
        pi->enable (a["enabled"]);
    }
    session.set_dirty ();
    ++revision;
}
