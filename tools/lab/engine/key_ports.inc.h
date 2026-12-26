// SPDX-License-Identifier: GPL-3.0-or-later
// PIN-06. External patches are local to the current graph. Only the
// endpoint label is retained for manual reconnection after device loss.
void device_key (Json const& a, Insert const& fx, uint64_t& revision) {
    require (live && graph_editable (),"stop_first");
    require (fx->has_sidechain () && a.contains ("in") && a["in"].is_number_unsigned () &&
        a["in"]<fx->sidechain_input_ports ().n_audio () && a.contains ("port") && a["port"].is_string () &&
        a.contains ("enabled") && a["enabled"].is_boolean (),"invalid_port");
    auto i=a["in"].get<uint32_t> ();
    auto name=a["port"].get<std::string> ();
    auto offered=physical (true);
    if (std::find (offered.begin (),offered.end (),name)==offered.end ()) offered=app_ports (true,offered);
    require (!session.engine ().port_is_mine (name) &&
             std::find (offered.begin (),offered.end (),name)!=offered.end (),"invalid_port");
    auto io=fx->sidechain_input ();
    auto dst=io->audio (i);
    bool enable=a["enabled"];
    if (dst->connected_to (name)==enable) return;
    require ((enable ? io->connect (dst,name) : io->disconnect (dst,name))==0,"patch_failed");
    owner.await ([&] { return dst->connected_to (name)==enable; },"detector connection timeout");
    port_hint (*fx->extra_xml (port_hints_node,true),true,false,i,name,enable);
    session.set_dirty ();
    ++revision;
}

Json external_keys (Insert const& fx) const {
    Json linked=Json::array (), counts=Json::array (), names=Json::array ();
    auto io=fx->sidechain_input ();
    auto hints=fx->extra_xml (port_hints_node);
    for (uint32_t i=0;io && i<io->n_ports ().n_audio ();++i) {
        std::vector<std::string> actual;
        io->audio (i)->get_connections (actual);
        std::set<std::string> ports, saved;
        for (auto const& name:actual)
            if (!session.engine ().port_is_mine (name) && g_utf8_validate (name.c_str (),name.size (),nullptr))
                ports.insert (name);
        if (hints) for (auto h:hints->children ("Hint")) {
            uint32_t ch=0;
            auto p=attr (*h,"name");
            if (h->get_property ("channel",ch) && ch==i && !p.empty () && p.size ()<=1024 &&
                saved.size ()<256 && !ports.count (p)) saved.insert (p);
        }
        counts.push_back (ports.size ());
        linked.push_back (ports);
        names.push_back (saved);
    }
    return {{"external_count",counts},{"external_sc",linked},{"sc_hints",names}};
}
