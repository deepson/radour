// SPDX-License-Identifier: GPL-3.0-or-later
// IO-10. Labels for the local picker only. These must never become native
// ExtConnection nodes or a source of automatic patch commands.
static constexpr char const* port_hints_node = "RadourPortHints";

static void port_hint (XMLNode& hints, bool input, bool midi, uint32_t channel, std::string const& name, bool enabled) {
    if (name.empty () || name.size ()>1024 || name.find (':')==std::string::npos) return;
    auto key=std::string (input ? "i" : "o") + (midi ? "m" : "a") + std::to_string (channel) + ":" + name;
    hints.remove_nodes_and_delete ("endpoint",key);
    if (!enabled || hints.children ().size () >= 256) return;
    auto item=hints.add_child ("Hint");
    item->set_property ("endpoint",key);
    item->set_property ("input",input);
    item->set_property ("midi",midi);
    item->set_property ("channel",channel);
    item->set_property ("name",name);
}

// The route owns the hints, so renaming it cannot redirect a saved label.
// Detector labels live on their own insert. Keep them separate from the
// route's main IO and never promote send labels into route inputs.
static void remember_ports (XMLNode& root) {
    auto routes=root.child ("Routes");
    if (!routes) return;
    for (auto r : routes->children ("Route")) {
        for (auto fx:r->children ("Processor")) for (auto sc:fx->children ("Processor")) {
            if (attr (*sc,"type")!="sidechain") continue;
            for (auto io:sc->children ("IO")) {
                if (attr (*io,"direction")!="Input") continue;
                uint32_t i=0;
                for (auto port:io->children ("Port")) {
                    if (attr (*port,"type")!="audio") continue;
                    for (auto link:port->children ("ExtConnection")) {
                        auto name=attr (*link,"other");
                        if (attr (*link,"for")!="JACK" || name.empty ()) continue;
                        auto extra=fx->child ("Extra");
                        if (!extra) extra=fx->add_child ("Extra");
                        auto hints=extra->child (port_hints_node);
                        if (!hints) hints=extra->add_child (port_hints_node);
                        port_hint (*hints,true,false,i,name,true);
                    }
                    ++i;
                }
            }
        }
        auto extra=r->child ("Extra");
        auto hints=extra ? extra->child (port_hints_node) : nullptr;
        for (auto io : r->children ("IO")) {
            bool input=attr (*io,"direction")=="Input";
            uint32_t audio=0, midi=0;
            for (auto port : io->children ("Port")) {
                auto type=attr (*port,"type");
                if (type!="audio" && type!="midi") continue;
                auto ch=type=="midi" ? midi++ : audio++;
                for (auto link : port->children ("ExtConnection")) {
                    auto name=attr (*link,"other");
                    if (attr (*link,"for")!="JACK" || name.empty ()) continue;
                    if (!extra) extra=r->add_child ("Extra");
                    if (!hints) hints=extra->add_child (port_hints_node);
                    port_hint (*hints,input,type=="midi",ch,name,true);
                }
            }
        }
    }
}

static Json port_hints (std::shared_ptr<Route> const& route) {
    Json result=Json::array ();
    if (auto hints=route->extra_xml (port_hints_node)) {
        for (auto item : hints->children ("Hint")) {
            if (result.size ()>=256) break;
            bool input=false, midi=false;
            uint32_t channel=0;
            auto name=attr (*item,"name");
            if (!item->get_property ("input",input) || !item->get_property ("midi",midi) ||
                !item->get_property ("channel",channel) || name.empty () || name.size ()>1024) continue;
            auto width=input ? route->n_inputs () : route->n_outputs ();
            if (channel<width.get (midi ? DataType::MIDI : DataType::AUDIO))
                result.push_back ({{"input",input},{"midi",midi},{"channel",channel},{"name",name}});
        }
    }
    return result;
}
