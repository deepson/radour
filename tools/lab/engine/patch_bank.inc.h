// SPDX-License-Identifier: GPL-3.0-or-later
// IO-01/09. One history entry for an internal group. A replacement names
// the previous destination explicitly. Other taps (and external ports)
// never participate in the transaction, even if they share an output.
struct BankLink {
    Strip target;
    uint32_t out, in;
    bool add;
};

void patch_bank (Strip const& r, Json const& a, uint64_t& revision) {
    require (graph_editable (),"stop_first");
    auto index=[&](char const* field) {
        require (a.contains (field) && a[field].is_number_unsigned () && a[field]<256,"invalid_port");
        return a[field].get<uint32_t> ();
    };
    for (auto k:{"type","mode","target","old_target"})
        require (a.contains (k) && a[k].is_string (),"invalid_port");
    require (!r->is_master () && (a["type"]=="audio" || a["type"]=="midi"),"invalid_port");
    DataType type=a["type"]=="midi" ? DataType::MIDI : DataType::AUDIO;
    auto first=index ("out"), input=index ("in"), old=index ("old_in"), n=index ("count");
    bool replace=a["mode"]=="replace", remove=a["mode"]=="remove";
    require (replace || ((remove || a["mode"]=="add") && a["old_target"]=="" && old==0),"invalid_port");
    require (n>=1 && n<=32 && first+n<=r->n_outputs ().get (type),"bank_width");
    auto routes=session.get_routes ();
    auto find=[&](Json const& id, uint32_t ch) -> Strip {
        for (auto const& t:*routes) if (t->id ().to_s ()==id) {
            require (t!=r && !t->is_monitor () && !t->is_auditioner (),"invalid_port");
            require (ch+n<=t->n_inputs ().get (type),"bank_width");
            return t;
        }
        throw Rejected {"unknown_route"};
    };
    auto dest=find (a["target"],input);
    auto from=replace ? find (a["old_target"],old) : Strip ();
    auto wired=[&](Strip const& t,uint32_t out,uint32_t in) {
        auto src=r->output ()->ports ()->port (type,out);
        return src->connected_to (t->input ()->ports ()->port (type,in).get ());
    };
    std::vector<BankLink> delta;
    for (uint32_t j=0;j<n;++j) {
        bool on=wired (dest,first+j,input+j);
        if (replace)
            require (!on && wired (from,first+j,old+j),"patch_conflict");
        if (on==remove) delta.push_back ({dest,first+j,input+j,!remove});
    }
    if (replace) for (uint32_t j=0;j<n;++j)
        delta.push_back ({from,first+j,old+j,false});
    if (delta.empty ()) return;
    edit ({[this,r,type,delta=std::move (delta)](double forward) {
        require (graph_editable (),"stop_first");
        // Resolve current ports again for redo after route destruction.
        // Preflight the entire group before changing its first member.
        auto io=r->output ();
        auto step=[&](size_t i) -> BankLink const& {
            return delta[forward ? i : delta.size ()-1-i];
        };
        auto connected=[&](BankLink const& e) {
            auto src=io->ports ()->port (type,e.out);
            auto dst=e.target->input ()->ports ()->port (type,e.in);
            return src->connected_to (dst.get ());
        };
        for (auto const& e:delta) {
            require (e.out<r->n_outputs ().get (type) && e.in<e.target->n_inputs ().get (type),"bank_width");
            bool add=forward ? e.add : !e.add;
            require (connected (e)!=add,"patch_conflict");
            require (!add || !e.target->feeds (r),"feedback_loop");
        }
        auto apply=[&](BankLink const& e, bool on) {
            auto src=io->ports ()->port (type,e.out);
            auto dst=e.target->input ()->ports ()->port (type,e.in);
            require ((on ? io->connect (src,dst->name ()) : io->disconnect (src,dst->name ()))==0,"patch_failed");
            owner.await ([&] { return connected (e)==on; },"bank connection timeout");
        };
        bool clean=!session.dirty ();
        size_t done=0;
        try {
            // Connect before disconnecting. The backend can publish more
            // than one JACK event, but Undo always restores the whole set.
            for (;done<delta.size ();++done) {
                auto const& e=step (done);
                apply (e,forward ? e.add : !e.add);
            }
            await_graph ();
        } catch (Rejected const&) {
            while (done) {
                auto const& e=step (--done);
                apply (e,forward ? !e.add : e.add);
            }
            await_graph ();
            if (clean) session.set_clean ();
            throw;
        }
        session.set_dirty ();
    },0,1,true},revision);
}
