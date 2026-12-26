// SPDX-License-Identifier: GPL-3.0-or-later
// IO-04. The GPUI profile owns group names and channel order. The engine
// only receives one explicit local operation. Recheck directions and data
// types against the running backend before touching any existing wires.
void device_bundle (Strip const& r, Json const& a, uint64_t& revision) {
    require (live && graph_editable (),"stop_first");
    require (!r->is_master () && a.contains ("input") && a["input"].is_boolean () &&
             a.contains ("enabled") && a["enabled"].is_boolean () && a.contains ("type") &&
             (a["type"]=="audio" || a["type"]=="midi") && a.contains ("channel") &&
             a["channel"].is_number_unsigned () && a["channel"]<256 &&
             a.contains ("ports") && a["ports"].is_array () && !a["ports"].empty () &&
             a["ports"].size ()<=32,"invalid_port");
    bool input=a["input"], enable=a["enabled"];
    DataType type=a["type"]=="audio" ? DataType::AUDIO : DataType::MIDI;
    auto io=input ? r->input () : r->output ();
    auto first=a["channel"].get<uint32_t> ();
    Proc processor;
    if (a["op"]=="device.insert_pair") {
        require (stopped () && type==DataType::AUDIO && !first &&
                 a.contains ("slot") && a["slot"].is_string (),"invalid_port");
        auto pi=port_insert (r,a["slot"].get<std::string> ());
        io=input ? pi->input () : pi->output ();
        require (!pi->enabled () && a["ports"].size ()==io->n_ports ().n_audio () &&
                 a["ports"].size ()<=2,"insert_wiring");
        processor=pi;
    } else if (a["op"]=="device.send_pair") {
        require (!input && type==DataType::AUDIO && !first && a["ports"].size ()==2 &&
                 a.contains ("slot") && a["slot"].is_string (),"invalid_port");
        auto send=stereo_send (find_aux (r,a["slot"].get<std::string> ()));
        require (bool (send),"unknown_send");
        processor=send;
        io=send->output ();
    } else require (!a.contains ("slot"),"invalid_port");
    require (first+a["ports"].size ()<=io->n_ports ().get (type),"bank_width");
    auto offered=physical (input,type);
    auto extra=app_ports (input,offered,type);
    std::set<std::string> available (offered.begin (),offered.end ());
    available.insert (extra.begin (),extra.end ());
    std::vector<std::pair<uint32_t,std::string>> changes;
    uint32_t ch=first;
    for (auto const& p:a["ports"]) {
        require (p.is_string (),"invalid_port");
        auto name=p.get<std::string> ();
        require (name.size ()<=1024 && name!=virtual_port && !session.engine ().port_is_mine (name) &&
                 available.erase (name)==1,"port_unavailable");
        auto local=io->ports ()->port (type,ch);
        if (!processor && enable && type==DataType::AUDIO)
            if (auto fx=io_point (r,input,ch))
                require (!input && !jack_end (fx)->audio (0)->connected_to (name),"io_fx_connected");
        if (enable && a["op"]=="device.insert_pair") {
            std::vector<std::string> now;
            local->get_connections (now);
            require (now.empty () || (now.size ()==1 && now[0]==name),"patch_conflict");
        }
        if (local->connected_to (name)!=enable) changes.emplace_back (ch,name);
        ++ch;
    }
    if (changes.empty ()) return;
    auto patch=[&](size_t k,bool on) {
        auto const& entry=changes[k];
        auto port=io->ports ()->port (type,entry.first);
        auto const& name=entry.second;
        if (port->connected_to (name)==on) return true;
        if (on ? io->connect (port,name) : io->disconnect (port,name)) return false;
        // The application may have vanished between the preflight and
        // this call. Do not wait for a port that no longer exists.
        owner.await ([&] {
            return port->connected_to (name)==on ||
                   !session.engine ().port_engine ().get_port_by_name (name);
        },"external group timeout");
        return port->connected_to (name)==on;
    };
    bool clean=!session.dirty ();
    size_t done=0;
    while (done<changes.size () && patch (done,enable)) ++done;
    bool complete=done==changes.size ();
    ch=first;
    for (auto const& p:a["ports"]) {
        auto const& name=p.get_ref<std::string const&> ();
        if (io->ports ()->port (type,ch)->connected_to (name)!=enable) complete=false;
        ++ch;
    }
    if (!complete) {
        bool restored=true;
        while (done) if (!patch (--done,!enable)) restored=false;
        if (clean && restored) session.set_clean ();
        require (restored,"bundle_changed");
        throw Rejected {"patch_failed"};
    }
    auto hints=processor ? processor->extra_xml (port_hints_node,true) : r->extra_xml (port_hints_node,true);
    for (auto const& entry:changes)
        port_hint (*hints,input,type==DataType::MIDI,entry.first,entry.second,enable);
    session.set_dirty ();
    ++revision;
}
