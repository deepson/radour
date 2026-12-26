// SPDX-License-Identifier: GPL-3.0-or-later
// PIN-07. Like PluginPinWidget::add_sidechain_port, call IO::add_port
// without acquiring the process lock. The route reconfigures synchronously.
// Only append or remove a free final port. Never renumber live detectors.
void resize_keys (Json const& a, Strip const& r, Insert const& fx, uint64_t& revision) {
    require (fx->has_sidechain () && a.contains ("count") && a["count"].is_number_unsigned (),"invalid_port");
    auto old=fx->sidechain_input_ports ().n_audio ();
    require (a["count"]>=1 && a["count"]<=64,"invalid_port");
    uint32_t n=a["count"].get<uint32_t> ();
    if (n==old) return;
    require ((old+1==n || n+1==old) && fx->input_streams ().n_audio ()+n<=128,"bank_width");
    auto id=fx->id ().to_s ();
    PinState previous (fx);
    edit ({[this,r,id,old,n,previous,saved=std::shared_ptr<PinState> ()](double forward) mutable {
        require (graph_editable () && stopped (),"stop_first");
        auto target=pin_target (r,id);
        uint32_t from=forward ? old : n, to=forward ? n : old;
        require (target->has_sidechain () && target->sidechain_input_ports ().n_audio ()==from,"patch_conflict");
        auto io=target->sidechain_input ();
        if (to<from) {
            require (!io->audio (to)->connected (),"protected_sidechain");
            if (auto hints=target->extra_xml (port_hints_node)) for (auto item:hints->children ("Hint")) {
                uint32_t ch=0;
                require (!item->get_property ("channel",ch) || ch!=to,"protected_sidechain");
            }
        }
        auto resize=[&](uint32_t count) {
            auto now=target->sidechain_input_ports ().n_audio ();
            if (now==count) return;
            int err=now<count ? io->add_port ("",DataType::AUDIO) : io->remove_port (io->audio (count));
            require (!err && target->sidechain_input_ports ().n_audio ()==count,"incompatible_pins");
        };
        bool clean=!session.dirty ();
        PinState original (target);
        try {
            resize (to);
            if (!forward || saved) {
                restore_pins (r,target,forward ? *saved : previous);
            } else {
                // A route may have rebuilt its automatic map for the new
                // input count. Keep the existing main and detector wires.
                PinState next (original);
                if (to<from) for (auto& m:next.in) {
                    for (uint32_t j=0;j<next.sinks.n_audio ();++j) {
                        bool valid=false;
                        auto ch=m.get (DataType::AUDIO,j,&valid);
                        if (valid && ch>=target->internal_streams ().n_audio ()) m.unset (DataType::AUDIO,j);
                    }
                }
                restore_pins (r,target,next);
                saved=std::make_shared<PinState> (target);
            }
        } catch (...) {
            resize (from);
            restore_pins (r,target,original);
            if (clean) session.set_clean ();
            throw;
        }
        await_graph ();
        session.set_dirty ();
    },0,1},revision);
}
