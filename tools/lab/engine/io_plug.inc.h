// SPDX-License-Identifier: GPL-3.0-or-later
// IO-08. Keep a real Session IOPlug outside the strip processor list.
// A pre plug is a recording source, a post plug is a playback destination.
// Only the local JACK picker may connect the other end.
using PortFX=std::shared_ptr<IOPlug>;

static bool mono_eq (PortFX const& fx) {
    auto mono=ChanCount (DataType::AUDIO,1);
    return fx && fx->plugin () && fx->type ()==LV2 && fx->plugin ()->unique_id ()=="urn:ardour:a-eq" &&
        fx->input ()->n_ports ()==mono && fx->output ()->n_ports ()==mono;
}

static std::shared_ptr<IO> local_end (PortFX const& fx) {
    return fx->is_pre () ? fx->output () : fx->input ();
}
static std::shared_ptr<IO> jack_end (PortFX const& fx) {
    return fx->is_pre () ? fx->input () : fx->output ();
}

PortFX io_point (Strip const& r,bool input,uint32_t ch,std::string id={}) const {
    auto io=input ? r->input () : r->output ();
    if (!io || ch>=io->n_ports ().n_audio ()) return {};
    auto list=session.io_plugs ();
    for (auto const& fx:*list)
        if (input==fx->is_pre () && (id.empty () || fx->id ().to_s ()==id) && mono_eq (fx) &&
            io->audio (ch)->connected_to (local_end (fx)->audio (0).get ())) return fx;
    return {};
}

// Do not hide an orphan, a shared plug or a second plug on the same
// channel. They are valid in Ardour but the local picker models one point.
void verify_port_processors () const {
    auto list=session.io_plugs ();
    if (list->empty ()) return;
    auto routes=session.get_routes ();
    std::set<std::string> seen;
    for (auto const& r:*routes) {
        if (r->is_singleton () || r->is_foldbackbus ()) continue;
        for (bool input:{true,false}) {
            auto width=(input ? r->n_inputs () : r->n_outputs ()).n_audio ();
            for (uint32_t ch=0;ch<width;++ch) {
                auto fx=io_point (r,input,ch);
                if (!fx) continue;
                std::vector<std::string> links;
                local_end (fx)->audio (0)->get_connections (links);
                require (links.size ()==1 && seen.insert (fx->id ().to_s ()).second &&
                         !jack_end (fx)->connected () && insert_control (fx,16),"unsupported_plugin");
            }
        }
    }
    require (seen.size ()==list->size (),"unsupported_plugin");
}

// Recording is allowed only from an already patched pre processor.
// Neither an arbitrary internal port nor a post plug may source a take.
bool io_record_source (Strip const& r,uint32_t ch,std::string const& name) const {
    auto fx=io_point (r,true,ch);
    if (!fx || session.engine ().make_port_name_non_relative (fx->output ()->audio (0)->name ())!=name) return false;
    std::vector<std::string> names;
    fx->input ()->audio (0)->get_connections (names);
    return names.size ()==1 && !session.engine ().port_is_mine (names[0]);
}

Json port_processors (Strip const& r,Patches& audio) const {
    auto points=Json::array ();
    if (session.io_plugs ()->empty ()) return points;
    for (bool input:{true,false}) {
        auto width=(input ? r->n_inputs () : r->n_outputs ()).n_audio ();
        for (uint32_t ch=0;ch<width;++ch) {
            auto fx=io_point (r,input,ch);
            if (!fx) continue;
            auto id=fx->id ().to_s ();
            auto level=insert_control (fx,16);
            require (bool (level),"unsupported_plugin");
            auto const local=session.engine ().make_port_name_non_relative (local_end (fx)->audio (0)->name ());
            std::vector<std::string> external;
            jack_end (fx)->audio (0)->get_connections (external);
            std::string hint;
            if (auto extra=r->extra_xml ("RadourIOPorts")) for (auto item:extra->children ("Point"))
                if (attr (*item,"slot")==id) hint=attr (*item,"port");
            if (input) audio.from.push_back ({ch,local});
            points.push_back ({{"slot",id},{"input",input},{"channel",ch},{"uri","urn:ardour:a-eq"},
                {"value",level->get_value ()},{"connected",!external.empty ()},
                {"ports",external},{"hint",hint},{"local",local}});
        }
    }
    return points;
}

// IO::~IO releases registered ports through the auto-connect thread. Its
// previous JACK names may still be busy on an immediate Redo or Undo.
// Wait before a new mutation, without holding the process lock.
std::set<std::string> retired_io_ports;
void wait_for_io_ports () {
    auto until=std::chrono::steady_clock::now ()+1s;
    while (!retired_io_ports.empty ()) {
        // get_port_by_name can put a retiring name back in the JACK
        // backend cache between local erase and jack_port_unregister.
        std::vector<std::string> present;
        session.engine ().port_engine ().get_ports ("",DataType::AUDIO,PortFlags (0),present);
        for (auto it=retired_io_ports.begin ();it!=retired_io_ports.end ();) {
            if (std::find (present.begin (),present.end (),*it)!=present.end ()) ++it;
            else it=retired_io_ports.erase (it);
        }
        if (retired_io_ports.empty ()) break;
        if (std::chrono::steady_clock::now ()>=until) {
            std::cerr << "lab-engine: previous IOPlug ports still registered\n";
            throw Rejected {"port_unavailable"};
        }
        session.auto_connect_thread_wakeup ();
        owner.pump ();
        std::this_thread::sleep_for (2ms);
    }
}

void io_history (Strip const& r,bool input,uint32_t ch,std::string id,uint64_t& revision) {
    bool adding=id.empty ();
    edit ({[this,r,input,ch,id,xml=std::shared_ptr<XMLNode> ()](double on) mutable {
        require (stopped () && graph_editable (),"stop_first");
        auto io=input ? r->input () : r->output ();
        require (!r->is_singleton () && !r->is_foldbackbus () && io && ch<io->n_ports ().n_audio (),"invalid_port");
        auto port=io->audio (ch);
        if (!on) {
            auto fx=io_point (r,input,ch,id);
            require (fx && !jack_end (fx)->connected (),"io_fx_connected");
            std::vector<std::string> taps;
            local_end (fx)->audio (0)->get_connections (taps);
            require (taps.size ()==1,"io_fx_connected");
            xml.reset (&fx->get_state ());
            detach_hardware (*xml);
            for (auto edge:xml->children ("IO")) for (auto p:edge->children ("Port"))
                p->remove_nodes_and_delete ("Connection");
            require (!io->disconnect (port,local_end (fx)->audio (0)->name ()),"patch_failed");
            auto retired={session.engine ().make_port_name_non_relative (fx->input ()->audio (0)->name ()),
                          session.engine ().make_port_name_non_relative (fx->output ()->audio (0)->name ())};
            require (session.unload_io_plugin (fx),"remove_failed");
            retired_io_ports.insert (retired.begin (),retired.end ());
            --plugins;
        } else {
            require (session.io_plugs ()->size ()<32 && !io_point (r,input,ch) &&
                     (!input || !port->connected ()),"io_fx_connected");
            wait_for_io_ports ();
            bool clean=!session.dirty ();
            PortFX fx;
            bool loaded=false;
            try {
                if (xml) {
                    fx=std::make_shared<IOPlug> (session);
                    require (!fx->set_state (*xml,PBD::Stateful::current_state_version) && fx->id ().to_s ()==id,
                             "unsupported_plugin");
                } else {
                    fx=std::make_shared<IOPlug> (session,new_effect (session,"urn:ardour:a-eq"),input);
                    id=fx->id ().to_s ();
                }
                session.load_io_plugin (fx);
                loaded=true;
                require (mono_eq (fx) && insert_control (fx,16) && !fx->input ()->connected () && !fx->output ()->connected (),"invalid_port");
                require (!io->connect (port,local_end (fx)->audio (0)->name ()),"patch_failed");
                owner.await ([&]{return io_point (r,input,ch,id)==fx;},"port effect connection timeout");
            } catch (AudioEngine::PortRegistrationFailure const&) {
                if (loaded) session.unload_io_plugin (fx);
                if (clean) session.set_clean ();
                throw Rejected {"port_unavailable"};
            } catch (...) {
                if (loaded) session.unload_io_plugin (fx);
                if (clean) session.set_clean ();
                throw;
            }
            ++plugins;
        }
        await_graph ();
        session.set_dirty ();
    },double (!adding),double (adding)},revision);
}

void edit_io_plug (Strip const& r,Json const& a,uint64_t& revision) {
    require (stopped () && graph_editable (),"stop_first");
    require (a.contains ("input") && a["input"].is_boolean () &&
             a.contains ("channel") && a["channel"].is_number_unsigned () && a["channel"]<256,"invalid_port");
    bool input=a["input"];
    auto ch=a["channel"].get<uint32_t> ();
    if (a["op"]=="console.io_add") return io_history (r,input,ch,{},revision);
    require (a.contains ("slot") && a["slot"].is_string () && a["slot"]!="","unknown_effect");
    auto id=a["slot"].get<std::string> ();
    auto fx=io_point (r,input,ch,id);
    require (bool (fx),"unknown_effect");
    if (a["op"]=="console.io_remove") return io_history (r,input,ch,id,revision);
    if (a["op"]=="console.io_level") {
        require (a.contains ("value") && a["value"].is_number (),"invalid_value");
        auto level=insert_control (fx,16);
        edit ({[this,r,id,input,ch](double v) {
            require (stopped () && graph_editable (),"stop_first");
            auto current=io_point (r,input,ch,id);
            require (bool (current),"unknown_effect");
            auto control=insert_control (current,16);
            require (control && writable (control) && std::isfinite (v) && v>=control->lower () && v<=control->upper (),"invalid_value");
            control->set_value (v,PBD::Controllable::NoGroup);
            session.set_dirty ();
        },level->get_value (),a["value"].get<double> ()},revision);
        return;
    }
    require (live && a["op"]=="device.io_patch" && a.contains ("enabled") && a["enabled"].is_boolean () &&
             a.contains ("port") && a["port"].is_string (),"invalid_port");
    auto name=a["port"].get<std::string> ();
    bool enable=a["enabled"];
    auto offered=physical (input);
    auto extra=app_ports (input,offered);
    offered.insert (offered.end (),extra.begin (),extra.end ());
    require (name.size ()<=1024 && !session.engine ().port_is_mine (name) &&
             std::find (offered.begin (),offered.end (),name)!=offered.end (),"port_unavailable");
    auto io=jack_end (fx);
    auto p=io->audio (0);
    require (enable ? !p->connected () : p->connected_to (name),"patch_conflict");
    // Prevent double monitoring at the same endpoint.
    require (!enable || !(input ? r->input () : r->output ())->audio (ch)->connected_to (name),"patch_conflict");
    require (!(enable ? io->connect (p,name) : io->disconnect (p,name)),"patch_failed");
    owner.await ([&]{return p->connected_to (name)==enable ||
           !session.engine ().port_engine ().get_port_by_name (name);},"port effect connection timeout");
    require (p->connected_to (name)==enable,"patch_failed");
    auto hints=r->extra_xml ("RadourIOPorts",true);
    hints->remove_nodes_and_delete ("slot",id);
    if (enable) {
        auto hint=hints->add_child ("Point");
        hint->set_property ("slot",id);
        hint->set_property ("port",name);
    }
    session.set_dirty ();
    ++revision;
}
