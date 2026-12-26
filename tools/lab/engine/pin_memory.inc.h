// SPDX-License-Identifier: GPL-3.0-or-later
// PIN-09. Three insert-local wiring snapshots in Processor/Extra. Leave
// automation, plugin state and actual device/send connections untouched.
static constexpr char const* pin_memory_node="RadourPinMemory";
static Json pin_signature (Insert const& fx) {
    auto widths=[](ChanCount const& c)->Json {return {c.n_audio (),c.n_midi ()};};
    return {{"schema",1},{"plugin",fx->plugin ()->unique_id ()},{"strict",fx->strict_io ()},
            {"inputs",widths (fx->input_streams ())},{"outputs",widths (fx->output_streams ())},
            {"sinks",widths (fx->natural_input_streams ())},{"sources",widths (fx->natural_output_streams ())},
            {"sidechain",widths (fx->sidechain_input_ports ())},{"bypass",fx->has_midi_bypass ()}};
}
static Json encode_wiring (Insert const& fx) {
    auto plane=[&](DataType type) {
        auto flat=[&](bool input) {
            Json values=Json::array ();
            auto n=(input ? fx->natural_input_streams () : fx->natural_output_streams ()).get (type);
            for (uint32_t j=0;j<fx->get_count ();++j) {
                auto pins=pin_vector (input ? fx->input_map (j) : fx->output_map (j),type,n);
                for (auto const& ch:pins) values.push_back (ch.is_null () ? Json (-1) : ch);
            }
            return values;
        };
        auto thru=pin_vector (fx->thru_map (),type,fx->output_streams ().get (type));
        for (auto& ch:thru) if (ch.is_null ()) ch=-1;
        return Json {{"instances",fx->get_count ()},{"incoming",flat (true)},{"outgoing",flat (false)},{"thru",thru}};
    };
    return {{"signature",pin_signature (fx)},{"manual",fx->custom_cfg ()},
            {"audio",plane (DataType::AUDIO)},{"midi",plane (DataType::MIDI)}};
}

static PinState decode_wiring (Insert const& fx, XMLNode const& item) {
    auto text=attr (item,"map");
    require (!text.empty () && text.size ()<=32768,"pin_memory_shape");
    auto data=Json::parse (text,nullptr,false);
    require (data.is_object () && data["signature"]==pin_signature (fx) &&
             data["manual"].is_boolean () && data["audio"].is_object () && data["midi"].is_object (),"pin_memory_shape");
    auto const& n=data["audio"]["instances"];
    require (n.is_number_unsigned () && n>0 && n<=64,"pin_memory_shape");
    uint32_t count=n.get<uint32_t> ();
    require ((uint64_t (fx->natural_input_streams ().n_total ())+fx->natural_output_streams ().n_total ())*count<=512,
             "pin_memory_shape");
    PinState state (fx);
    state.manual=data["manual"].get<bool> ();
    state.in.assign (count,ChanMapping ());
    state.out.assign (count,ChanMapping ());
    state.thru=ChanMapping ();
    replace_pin_plane (data["audio"],fx,state,DataType::AUDIO);
    replace_pin_plane (data["midi"],fx,state,DataType::MIDI);
    return state;
}
static Json memory_status (Insert const& fx) {
    auto node=fx->extra_xml (pin_memory_node);
    Json result=Json::array ();
    for (auto key:{"A","B","C"}) {
        auto item=node ? node->child (key) : nullptr;
        if (!item) {
            result.push_back ("empty");
            continue;
        }
        try {
            auto state=decode_wiring (fx,*item);
            result.push_back (state.manual==fx->custom_cfg () && state.same_wiring (PinState (fx)) ? "matching" : "ready");
        } catch (Rejected const&) {
            result.push_back ("incompatible");
        }
    }
    return result;
}

void pin_memory (Json const& a, Strip const& r, Insert const& fx, uint64_t& revision) {
    require (a.contains ("mode") && a["mode"].is_string () && a.contains ("bank") &&
             a["bank"].is_number_unsigned () && a["bank"]<3,"invalid_port");
    std::string key (1,"ABC"[a["bank"].get<uint32_t> ()]);
    auto parent=fx->extra_xml (pin_memory_node);
    auto item=parent ? parent->child (key.c_str ()) : nullptr;
    auto id=fx->id ().to_s ();
    if (a["mode"]=="recall") {
        require (item,"pin_memory_empty");
        PinState original (fx), restored=decode_wiring (fx,*item);
        if (restored.manual==original.manual && restored.same_wiring (original)) return;
        auto signature=pin_signature (fx);
        edit ({[this,r,id,original,restored,signature](double forward) {
            require (stopped () && graph_editable (),"stop_first");
            auto target=pin_target (r,id);
            require (pin_signature (target)==signature,"pin_memory_shape");
            PinState before (target);
            auto const& state=forward ? restored : original;
            bool clean=!session.dirty ();
            try {
                restore_pins (r,target,state);
                require (state.manual==target->custom_cfg () && pin_signature (target)==signature,"pin_memory_shape");
            } catch (...) {
                restore_pins (r,target,before);
                if (clean) session.set_clean ();
                throw;
            }
            if (state.manual!=before.manual || state.in.size ()!=before.in.size ()) await_graph ();
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    require (a["mode"]=="store" || a["mode"]=="replace" || a["mode"]=="erase","invalid_port");
    if (a["mode"]=="store") require (!item,"pin_memory_occupied");
    else require (item,"pin_memory_empty");
    std::shared_ptr<XMLNode> previous, next;
    if (item) previous=std::make_shared<XMLNode> (*item);
    if (a["mode"]!="erase") {
        auto encoded=encode_wiring (fx).dump ();
        if (item && attr (*item,"map")==encoded) return;
        next=std::make_shared<XMLNode> (key);
        next->set_property ("map",encoded);
        auto state=decode_wiring (fx,*next);
        require (state.same_wiring (PinState (fx)),"pin_memory_shape");
    }
    edit ({[this,r,id,key,previous,next](double forward) {
        require (stopped () && graph_editable (),"stop_first");
        auto node=pin_target (r,id)->extra_xml (pin_memory_node,true);
        auto const& selected=forward ? next : previous;
        node->remove_nodes_and_delete (key);
        if (selected) node->add_child_copy (*selected);
        session.set_dirty ();
    },0,1},revision);
}
