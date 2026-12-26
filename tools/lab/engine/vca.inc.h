// SPDX-License-Identifier: GPL-3.0-or-later
// MIX-05. A VCA has no signal ports. Assignment, gain ratios and changes to
// existing automation on detach belong to libardour, not a second bus graph.
using VcaStrip = std::shared_ptr<Stripable>;
using VcaMaster = std::shared_ptr<VCA>;
using VcaXml = std::shared_ptr<XMLNode>;

static std::string vca_id (VcaMaster const& v) { return "vca:" + std::to_string (v->number ()); }
VcaMaster find_vca (int n) const {
    auto v=session.vca_manager ().vca_by_number (n);
    require (bool (v), "unknown_vca");
    return v;
}

VcaStrip vca_child (std::string const& id) const {
    for (auto const& v : session.vca_manager ().vcas ()) if (vca_id (v)==id) return v;
    auto routes=session.get_routes ();
    for (auto const& r : *routes) if (r->id ().to_s ()==id) {
        require (!r->is_master () && !r->is_monitor () && !r->is_auditioner () &&
                 (!r->route_group () || !r->route_group ()->has_control_master ()), "protected_route");
        return r;
    }
    throw Rejected {"unknown_route"};
}

bool manual_control (std::shared_ptr<AutomationControl> const& c) const {
    return c && c->writable () && c->automation_state ()==Off;
}

bool manual_gain (std::shared_ptr<GainControl> const& g) const {
    return manual_control (g) && (!g->slaved () || g->get_masters_value ()>0.);
}

// Clamp a user's request to the domain of the underlying local fader.
// Leave the exact pre-gesture (potentially over-unity) level intact for undo.
double fader_target (std::shared_ptr<GainControl> const& g, double value) const {
    require (manual_gain (g), "protected_gain");
    require (std::isfinite (value) && value>=g->lower () && value<=g->upper ());
    return g->slaved () ? std::min (value,g->upper () * g->get_masters_value ()) : value;
}

using VcaMembers = std::map<int,std::vector<std::string>>;
VcaMembers vca_members () const {
    VcaMembers members;
    auto vcas=session.vca_manager ().vcas ();
    if (vcas.empty ()) return members;
    auto add=[&] (VcaStrip const& child, std::string const& id) {
        for (auto const& p : child->masters (session.vca_manager_ptr ())) {
            if (p) members[p->number ()].push_back (id);
        }
    };
    auto routes=session.get_routes ();
    for (auto const& r : *routes) add (r,r->id ().to_s ());
    for (auto const& v : vcas) add (v,vca_id (v));
    return members;
}

bool vca_free (VcaMaster const& v, VcaMembers const& members) const {
    if (members.count (v->number ()) || v->slaved () || !manual_control (v->gain_control ()) ||
        !manual_control (v->mute_control ()) || !manual_control (v->solo_control ()) ||
        v->solo_control ()->self_soloed () || v->mute_control ()->muted_by_self ()) return false;
    for (auto const& g : session.route_groups ()) if (g->group_master_number ()==v->number ()) return false;
    return true;
}

Json vca_rows () const {
    Json items=Json::array ();
    auto members=vca_members ();
    for (auto const& v : session.vca_manager ().vcas ()) {
        auto g=v->gain_control ();
        auto s=v->solo_control ();
        auto m=v->mute_control ();
        bool free=vca_free (v,members);
        auto& routes=members[v->number ()];
        std::sort (routes.begin (),routes.end ());
        items.push_back ({{"id",vca_id (v)},{"number",v->number ()},{"name",v->name ()},{"members",routes},
            {"rgb",v->presentation_info ().color ()>>8},{"gain",g->get_value ()},{"max",g->upper ()},
            {"writable",manual_gain (g)},{"removable",free},
            {"solo",s->self_soloed ()},{"implicit_solo",s->soloed_by_masters ()},
            {"mute",m->muted_by_self ()},{"implicit_mute",m->muted_by_masters ()}});
    }
    std::sort (items.begin (),items.end (),[] (Json const& a, Json const& b){return a["number"]<b["number"];});
    return items;
}

void vca_stopped () const {
    require (!capture && stopped () && !armed () && requested_scene<0, "stop_first");
}

// Never retain a master via the edit log. VCAManager numbers and automation
// control IDs must survive create -> undo -> redo, including nested graphs.
void vca_presence (Json const& a, bool create, uint64_t& revision) {
    vca_stopped ();
    auto& vm=session.vca_manager ();
    auto xml=std::make_shared<XMLNode> (VCAManager::xml_node_name);
    std::vector<int> numbers;
    std::string name;
    int count=1;
    if (create) {
        require (a.contains ("name") && a["name"].is_string () && a.contains ("count") &&
            a["count"].is_number_unsigned () && a["count"]>=1 && a["count"]<=16);
        count=a["count"];
        name=a["name"].get<std::string> ();
        require (valid_channel_name (name), "invalid_name");
        require (vm.n_vcas ()+count<=64 && VCA::get_next_vca_number ()>0 &&
                 VCA::get_next_vca_number ()<=INT32_MAX-count, "vca_limit");
        if (count>1 && name.find ("%n")==std::string::npos) name+=" %n";
    } else {
        auto v=find_vca (a["number"].get<int> ());
        require (vca_free (v,vca_members ()), "vca_in_use");
        numbers.push_back (v->number ());
        xml->add_child_nocopy (v->get_state ());
    }
    edit ({[this,xml,name,count,numbers] (double present) mutable {
        vca_stopped ();
        auto& manager=session.vca_manager ();
        if (!present) {
            auto members=vca_members ();
            for (auto n : numbers) require (vca_free (find_vca (n),members), "vca_in_use");
            for (auto i=numbers.rbegin ();i!=numbers.rend ();++i) manager.remove_vca (find_vca (*i));
        } else if (numbers.empty ()) {
            auto added=manager.create_vca (count,name);
            static constexpr uint32_t colors[]={0xaa3939ff,0xffaaaaff,0x699ecaff,0x9ec572ff,0xcc9b5bff,0x9d87c0ff};
            for (auto const& v : added) {
                numbers.push_back (v->number ());
                v->presentation_info ().set_color (colors[(v->number ()-1)%6]);
                xml->add_child_nocopy (v->get_state ());
            }
        } else {
            for (auto n : numbers) require (!manager.vca_by_number (n), "vca_conflict");
            require (!manager.set_state (*xml,CURRENT_SESSION_FILE_VERSION), "vca_state");
            for (auto n : numbers) if (VCA::get_next_vca_number ()<=n) VCA::set_next_vca_number (n+1);
        }
        session.set_dirty ();
    },double (!create),double (create)},revision);
}

// remove_master folds master levels into both the raw gain and existing
// envelopes. Restoring only the edge re-anchors the ratio at today's value.
// Save the original ratios, raw control and lists for an exact inverse.
struct VcaBefore {
    VcaXml ratios;
    double raw;
    std::vector<VcaXml> curves;
};
using VcaControls = std::vector<std::shared_ptr<SlavableAutomationControl>>;
static VcaControls vca_controls (VcaStrip const& r) {
    return {r->gain_control (),r->mute_control (),r->solo_control ()};
}
VcaBefore vca_before (VcaStrip const& r) const {
    auto g=r->gain_control ();
    VcaBefore before{VcaXml (&g->get_state ()),g->get_double (),{}};
    before.ratios->remove_property ("value");
    for (auto const& c : vca_controls (r))
        before.curves.emplace_back (c->alist () && !c->alist ()->empty () ? &c->alist ()->get_state () : nullptr);
    return before;
}

void restore_vca (VcaStrip const& r, VcaBefore const& before) {
    auto g=r->gain_control ();
    require (!g->SlavableAutomationControl::set_state (*before.ratios,CURRENT_SESSION_FILE_VERSION), "vca_state");
    {
        PBD::Mutex::Lock lock (session.engine ().process_lock ());
        g->use_saved_master_ratios ();
        g->set_double (before.raw);
    }
    auto controls=vca_controls (r);
    for (size_t i=0;i<controls.size ();++i) if (before.curves[i])
        require (!controls[i]->alist ()->set_state (*before.curves[i],CURRENT_SESSION_FILE_VERSION), "vca_curve");
    g->Changed (false,PBD::Controllable::NoGroup);
}

// libardour walks all paths both for scalar gain and per-sample curves.
// Bound the resulting work *before* introducing a new recursive assignment.
void check_vca_graph (std::string const& child, int parent) const {
    std::map<std::string,std::vector<std::string>> graph;
    auto members=vca_members ();
    for (auto const& v : session.vca_manager ().vcas ())
        for (auto const& id : members[v->number ()]) graph[id].push_back (vca_id (v));
    graph[child].push_back (vca_id (find_vca (parent)));
    std::map<std::string,int> paths;
    std::function<int(std::string const&)> visit=[&] (std::string const& id) {
        auto p=paths.find (id);
        if (p!=paths.end ()) {
            require (p->second!=0, "vca_cycle");
            return p->second;
        }
        paths[id]=0;
        int n=1;
        for (auto const& above : graph[id]) {
            n+=visit (above);
            require (n<=256, "vca_limit");
        }
        return paths[id]=n;
    };
    for (auto const& item : graph) visit (item.first);
}

void vca_assign (std::string const& id, int n, bool enable, uint64_t& revision) {
    vca_stopped ();
    require (n || !enable);
    auto r=vca_child (id);
    require (!frozen_track (std::dynamic_pointer_cast<Route> (r)),"frozen_track");
    auto parents=r->masters (session.vca_manager_ptr ());
    std::vector<int> targets;
    if (n) {
        auto parent=find_vca (n);
        if ((std::find (parents.begin (),parents.end (),parent)!=parents.end ())==enable) return;
        if (enable) check_vca_graph (id,n);
        targets.push_back (n);
    } else {
        for (auto const& p : parents) if (p) targets.push_back (p->number ());
        if (targets.empty ()) return;
    }
    auto before=vca_before (r);
    edit ({[this,id,targets,enable,before] (double forward) {
        vca_stopped ();
        auto r=vca_child (id);
        for (auto const& c : vca_controls (r)) require (c && !c->automation_write (), "protected_control");
        for (auto number : targets) {
            auto v=find_vca (number);
            for (auto const& c : vca_controls (v)) require (manual_control (c), "protected_control");
            if (forward && enable) require (v->gain_control ()->get_value ()>0., "vca_silent");
        }
        for (auto number : targets) {
            auto v=find_vca (number);
            if (bool (forward)==enable) r->assign (v);
            else r->unassign (v);
        }
        if (!forward) restore_vca (r,before);
        session.set_dirty ();
    },0,1},revision);
}

void vca_edit (Json const& a, uint64_t& revision) {
    auto op=a["op"].get<std::string> ();
    if (op=="console.vca_create") return vca_presence (a,true,revision);
    require (a.contains ("number") && a["number"].is_number_unsigned () && a["number"]<=INT32_MAX);
    int n=a["number"];
    if (op=="console.vca_remove") return vca_presence (a,false,revision);
    if (op=="console.vca_assign") {
        require (a.contains ("route") && a["route"].is_string () && a.contains ("enabled") && a["enabled"].is_boolean ());
        return vca_assign (a["route"].get<std::string> (),n,a["enabled"].get<bool> (),revision);
    }
    auto v=find_vca (n);
    if (op=="console.vca_rename") {
        require (a.contains ("name") && a["name"].is_string ());
        auto name=a["name"].get<std::string> (), old=v->name ();
        require (valid_channel_name (name), "invalid_name");
        if (name==old) return;
        edit ({[this,n,name,old] (double forward) {
            find_vca (n)->set_name (forward ? name : old);
            session.set_dirty ();
        },0,1},revision);
    } else if (op=="console.vca_gain") {
        require (a.contains ("value") && a["value"].is_number ());
        auto g=v->gain_control ();
        auto value=a["value"].get<double> ();
        value=fader_target (g,value);
        edit ({[this,n] (double level) {
            apply (find_vca (n)->gain_control (),level);
        },g->get_value (),value},revision);
    } else {
        require ((op=="console.vca_mute" || op=="console.vca_solo") && a.contains ("enabled") && a["enabled"].is_boolean ());
        bool solo=op=="console.vca_solo";
        auto state=[solo] (VcaMaster const& m) {return solo ? m->solo_control ()->self_soloed () : m->mute_control ()->muted_by_self ();};
        edit ({[this,n,solo,state] (double value) {
            auto m=find_vca (n);
            std::shared_ptr<AutomationControl> c=m->mute_control ();
            if (solo) c=m->solo_control ();
            require (manual_control (c), "protected_control");
            session.set_control (c,value,PBD::Controllable::NoGroup);
            owner.await ([&] {return state (m)==bool (value);}, "VCA switch timeout");
            session.set_dirty ();
        },double (state (v)),double (a["enabled"].get<bool> ())},revision);
    }
}
