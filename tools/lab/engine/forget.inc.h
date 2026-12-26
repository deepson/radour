// SPDX-License-Identifier: GPL-3.0-or-later
// Forget a single stale label without making or breaking a JACK connection.
// Like local device changes this is only available from the GPUI picker.
void forget_device (Json const& a, Strip const& r, uint64_t& revision) {
    require (live && graph_editable (),"stop_first");
    require (!r->is_master () && a.contains ("input") && a["input"].is_boolean () &&
             a.contains ("type") && (a["type"]=="audio" || a["type"]=="midi") &&
             a.contains ("channel") && a["channel"].is_number_unsigned () && a["channel"]<256 &&
             a.contains ("port") && a["port"].is_string (),"invalid_port");
    bool input=a["input"], midi=a["type"]=="midi";
    DataType type=midi ? DataType::MIDI : DataType::AUDIO;
    auto ch=a["channel"].get<uint32_t> ();
    auto name=a["port"].get<std::string> ();
    auto io=input ? r->input () : r->output ();
    auto hints=r->extra_xml (port_hints_node);
    if (a.contains ("slot")) {
        require (input && !midi && a["slot"].is_string (),"invalid_port");
        auto fx=pin_target (r,a["slot"].get<std::string> ());
        require (fx->has_sidechain (),"invalid_port");
        io=fx->sidechain_input ();
        hints=fx->extra_xml (port_hints_node);
    }
    require (hints && io && ch<io->n_ports ().get (type) &&
             !name.empty () && name.size ()<=1024 && name.find (':')!=std::string::npos,"invalid_port");
    require (!io->ports ()->port (type,ch)->connected_to (name),"patch_conflict");
    auto before=hints->children ().size ();
    port_hint (*hints,input,midi,ch,name,false);
    require (hints->children ().size ()<before,"patch_conflict");
    session.set_dirty ();
    ++revision;
}
