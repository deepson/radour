// SPDX-License-Identifier: GPL-3.0-or-later
// IO-10. An external endpoint can disappear even after JACK accepted the
// request. Query the actual backend list, not a cached port handle. Do not
// turn a departed client into a fatal timeout on the graph owner.
bool external_patch (std::shared_ptr<IO> const& io,std::shared_ptr<Port> const& local,
                     std::string const& remote,bool enable) {
    if (local->connected_to (remote)==enable) return true;
    if (enable ? io->connect (local,remote) : io->disconnect (local,remote)) return false;
    owner.await ([&] {
        if (local->connected_to (remote)==enable) return true;
        std::vector<std::string> present;
        session.engine ().port_engine ().get_ports ("",local->type (),local->receives_input () ? IsOutput : IsInput,present);
        return std::find (present.begin (),present.end (),remote)==present.end ();
    },"external patch timeout");
    return local->connected_to (remote)==enable;
}

// IO-01/05. Compare all input connections before changing any. Another
// JACK client can edit the graph without incrementing our revision.
void input_bank (std::shared_ptr<Route> const& r,Json const& a,uint64_t& revision) {
    require (graph_editable (),"stop_first");
    auto const n=r->n_inputs ().n_audio ();
    require (!r->is_master () && n>=2 && n<=8 && a.contains ("ports") &&
             a["ports"].is_array () && a["ports"].size ()==n &&
             a.contains ("enabled") && a["enabled"].is_boolean (),"invalid_port");
    auto const offered=physical (true);
    using Bank=std::vector<std::string>;
    Bank desired;
    for (auto const& p:a["ports"]) {
        require (p.is_string (),"invalid_port");
        auto name=p.get<std::string> ();
        auto split=name.find (':');
        require (split!=std::string::npos && name.size ()<=1024 &&
                 (desired.empty () || desired.front ().compare (0,split+1,name,0,split+1)==0),"invalid_port");
        desired.push_back (name);
    }
    require (std::search (offered.begin (),offered.end (),desired.begin (),desired.end ())!=offered.end (),"port_unavailable");
    auto io=r->input ();
    auto read=[&](Bank& actual) {
        actual.assign (n,"");
        for (uint32_t ch=0;ch<n;++ch) {
            std::vector<std::string> links;
            io->audio (ch)->get_connections (links);
            if (links.empty ()) continue;
            if (links.size ()!=1 || session.engine ().port_is_mine (links[0])) return false;
            actual[ch]=links[0];
        }
        return true;
    };
    Bank before;
    require (read (before),"input_conflict");
    if (a["op"]=="device.input_bank_checked") {
        require (a.contains ("expected") && a["expected"]==before,"bank_changed");
    } else if (a["enabled"]==true) {
        // Old clients may fill open inputs, but cannot authorize replacing
        // a different connection they never identified.
        for (uint32_t ch=0;ch<n;++ch)
            require (before[ch].empty () || before[ch]==desired[ch],"bank_changed");
    }
    if (a["enabled"]==false) {
        require (before==desired,"input_conflict");
        desired.assign (n,"");
    }
    if (before==desired) return;
    bool clean=!session.dirty ();
    // Keep an inverse for precisely the legs we changed. Never sweep a
    // whole bank on failure or remove a link added by a different client.
    std::vector<std::pair<uint32_t,bool>> done;
    done.reserve (n*2);
    auto apply=[&] {
        for (uint32_t ch=0;ch<n;++ch) {
            if (before[ch]==desired[ch]) continue;
            auto p=io->audio (ch);
            if (!before[ch].empty ()) {
                if (!p->connected_to (before[ch]) || !external_patch (io,p,before[ch],false)) return false;
                done.emplace_back (ch,false);
            }
            if (!desired[ch].empty ()) {
                if (p->connected () || !external_patch (io,p,desired[ch],true)) return false;
                done.emplace_back (ch,true);
            }
        }
        Bank actual;
        return read (actual) && actual==desired;
    };
    if (!apply ()) {
        for (auto it=done.rbegin ();it!=done.rend ();++it) {
            auto ch=it->first;
            auto p=io->audio (ch);
            if (it->second) external_patch (io,p,desired[ch],false);
            else if (!p->connected ()) external_patch (io,p,before[ch],true);
        }
        Bank actual;
        require (read (actual) && actual==before,"bundle_changed");
        if (clean) session.set_clean ();
        throw Rejected {"patch_failed"};
    }
    auto hints=r->extra_xml (port_hints_node,true);
    for (uint32_t ch=0;ch<n;++ch) {
        if (before[ch]==desired[ch]) continue;
        port_hint (*hints,true,false,ch,before[ch],false);
        port_hint (*hints,true,false,ch,desired[ch],true);
    }
    session.set_dirty ();
    ++revision;
}
