// SPDX-License-Identifier: GPL-3.0-or-later
// PIN-01/02/04/05/06/07/09. Use the same PluginInsert maps as
// gtk2_ardour/plugin_pin_dialog.cc. Keep each data type independent. Channel and instance indices start at 0.
using Insert = std::shared_ptr<PluginInsert>;
struct PinState {
    bool manual, sc;
    ChanCount sinks, outputs;
    std::vector<ChanMapping> in,out;
    ChanMapping thru;
    explicit PinState (Insert const& fx)
        : manual (fx->custom_cfg ()), sc (fx->has_sidechain ()),
          sinks (fx->natural_input_streams ()), outputs (fx->output_streams ()), thru (fx->thru_map ()) {
        for (uint32_t i=0;i<fx->get_count ();++i) {
            in.push_back (fx->input_map (i));
            out.push_back (fx->output_map (i));
        }
    }
    bool same_wiring (PinState const& s) const {
        return in==s.in && out==s.out && thru==s.thru;
    }
};
static bool pin_capable (Insert const& fx) {
    return fx && fx->plugin () && fx->get_count ()>0 && fx->get_count ()<=64 &&
           fx->internal_streams ().n_audio ()<=128 && fx->internal_streams ().n_midi ()<=128 &&
           fx->output_streams ().n_audio ()<=128 && fx->output_streams ().n_midi ()<=128 &&
           (uint64_t (fx->natural_input_streams ().n_total ())+fx->natural_output_streams ().n_total ())*fx->get_count ()<=512;
}
Insert pin_target (Strip const& r, std::string const& id) const {
    for (auto const& p : visible_chain (r)) {
        if (p->id ().to_s ()!=id) continue;
        auto fx=std::dynamic_pointer_cast<PluginInsert> (p);
        require (pin_capable (fx),"incompatible_pins");
        return fx;
    }
    throw Rejected {"unknown_effect"};
}
static Json pin_vector (ChanMapping const& map, DataType type, uint32_t count) {
    Json values=Json::array ();
    for (uint32_t i=0;i<count;++i) {
        bool valid=false;
        auto ch=map.get (type,i,&valid);
        values.push_back (valid ? Json (ch) : Json (nullptr));
    }
    return values;
}
static Json pin_plane (Insert const& fx, DataType type) {
    auto ni=fx->natural_input_streams ().get (type);
    auto no=fx->natural_output_streams ().get (type);
    Json in=Json::array (), out=Json::array (), sinks=Json::array (), sources=Json::array ();
    for (uint32_t i=0;i<ni;++i) {
        auto pin=fx->plugin ()->describe_io_port (type,true,i);
        sinks.push_back ({pin.name,pin.is_sidechain});
    }
    for (uint32_t i=0;i<no;++i)
        sources.push_back (fx->plugin ()->describe_io_port (type,false,i).name);
    for (uint32_t n=0;n<fx->get_count ();++n) {
        in.push_back (pin_vector (fx->input_map (n),type,ni));
        out.push_back (pin_vector (fx->output_map (n),type,no));
    }
    return {{"type",type==DataType::MIDI ? "midi" : "audio"},{"sinks",sinks},{"sources",sources},
            {"incoming",in},{"outgoing",out},{"thru",pin_vector (fx->thru_map (),type,fx->output_streams ().get (type))}};
}
#include "key_ports.inc.h"

Json pin_snapshot (Insert const& fx) const {
    if (!pin_capable (fx)) return nullptr;
    Json sc=Json::array ();
    Json keys=Json::array ();
    if (auto io=fx->sidechain_input ()) {
        auto routes=session.get_routes ();
        for (uint32_t i=0;i<io->n_ports ().n_audio ();++i) {
            Json links=Json::array (),sends=Json::array ();
            auto dst=io->audio (i);
            for (auto const& r : *routes) {
                if (r->is_auditioner () || r->is_monitor ()) continue;
                for (uint32_t j=0;j<r->n_outputs ().n_audio ();++j)
                    if (r->output ()->audio (j)->connected_to (dst.get ()))
                        links.push_back ({r->id ().to_s (),j});
                for (auto const& p : visible_chain (r))
                    if (auto s=key_send (p); s && s->output ()->connected_to (dst->name ()))
                        sends.push_back ({r->id ().to_s (),s->id ().to_s ()});
            }
            std::sort (links.begin (),links.end ());
            std::sort (sends.begin (),sends.end ());
            keys.push_back (sends);
            sc.push_back (links);
        }
    }
    auto result=pin_plane (fx,DataType::AUDIO);
    result.update (external_keys (fx));
    result["memory"]=memory_status (fx);
    result["port_controls"]=true;
    auto midi=pin_plane (fx,DataType::MIDI);
    midi["bypass"]=fx->has_midi_bypass ();
    midi["sidechains"]=fx->sidechain_input_ports ().n_midi ();
    result.update (Json {{"manual",fx->custom_cfg ()},{"strict",fx->strict_io ()},{"sidechain",fx->has_sidechain ()},
                         {"sc",sc},{"keys",keys},{"midi",midi}});
    return result;
}

void set_sc (Strip const& r, Insert const& fx, bool enabled) {
    if (enabled==fx->has_sidechain ()) return;
    if (!enabled) {
        auto ports=fx->sidechain_input_ports ();
        auto pins=fx->sidechain_input_pins ();
        if (pins.n_total ()==0) pins.set_audio (1);
        require (!fx->sidechain_input ()->connected () && ports==pins,"protected_sidechain");
        // An offline key is still assigned. Removing the sidechain would
        // hide its label and prevent the user from clearing it explicitly.
        if (auto hints=fx->extra_xml (port_hints_node))
            require (hints->children ("Hint").empty (),"protected_sidechain");
    }
    require (r->add_remove_sidechain (fx,enabled),"incompatible_pins");
}
void set_pin_config (Strip const& r, Insert const& fx, uint32_t count, ChanCount outs, ChanCount sinks) {
    bool ok=count ? r->customize_plugin_insert (fx,count,outs,sinks) : r->reset_plugin_insert (fx);
    require (ok,"incompatible_pins");
}
void install_wires (Insert const& fx, PinState const& state) {
    require (fx->get_count ()==state.in.size () && fx->output_streams ()==state.outputs &&
        fx->natural_input_streams ()==state.sinks,"incompatible_pins");
    // Displace all old output owners first. sanitize_maps() rejects
    // double occupancy and would otherwise drop one side of a swap.
    PBD::Mutex::Lock lock (session.engine ().process_lock ());
    fx->set_thru_map (ChanMapping ());
    for (uint32_t n=0;n<fx->get_count ();++n) fx->set_output_map (n,ChanMapping ());
    for (uint32_t n=0;n<fx->get_count ();++n) {
        fx->set_input_map (n,state.in[n]);
        fx->set_output_map (n,state.out[n]);
    }
    fx->set_thru_map (state.thru);
}
void restore_pins (Strip const& r, Insert const& fx, PinState const& state) {
    set_sc (r,fx,state.sc);
    if (state.manual!=fx->custom_cfg () || state.in.size ()!=fx->get_count () || state.outputs!=fx->output_streams ())
        set_pin_config (r,fx,state.manual ? state.in.size () : 0,state.outputs,state.sinks);
    if (!state.same_wiring (PinState (fx))) install_wires (fx,state);
    require (state.same_wiring (PinState (fx)),"incompatible_pins");
}

#include "key_sends.inc.h"

void patch_sc (Json const& a, Strip const& r, Insert const& fx, uint64_t& revision) {
    require (fx->has_sidechain () && a.contains ("source") && a["source"].is_string () &&
        a.contains ("in") && a["in"].is_number_unsigned () && a.contains ("out") && a["out"].is_number_unsigned () &&
        a.contains ("enabled") && a["enabled"].is_boolean (),"invalid_port");
    Strip src;
    auto routes=session.get_routes ();
    for (auto const& row : *routes) if (a["source"]==row->id ().to_s ()) src=row;
    require (src && src!=r && !src->is_master () && !src->is_monitor () && !src->is_auditioner () &&
        a["in"]<fx->sidechain_input_ports ().n_audio () && a["out"]<src->n_outputs ().n_audio (),"invalid_port");
    auto i=a["in"].get<uint32_t> (), o=a["out"].get<uint32_t> ();
    bool old=src->output ()->audio (o)->connected_to (fx->sidechain_input ()->audio (i).get ());
    edit ({[this,src,r,id=fx->id ().to_s (),i,o](double on) {
        require (graph_editable (),"stop_first");
        auto target=pin_target (r,id);
        require (target->has_sidechain () && i<target->sidechain_input_ports ().n_audio () &&
                 o<src->n_outputs ().n_audio (),"invalid_port");
        auto io=src->output ();
        auto from=io->audio (o);
        auto to=target->sidechain_input ()->audio (i);
        if (from->connected_to (to.get ())==bool (on)) return;
        require (!on || !r->feeds (src),"feedback_loop");
        require ((on ? io->connect (from,to->name ()) : io->disconnect (from,to->name ()))==0,"patch_failed");
        owner.await ([&] {return from->connected_to (to.get ())==bool (on);},"sidechain patch timeout");
        await_graph ();
        session.set_dirty ();
    },double (old),double (a["enabled"].get<bool> ()),true},revision);
}

// Replace one data type as a single transaction. Validate the entire request
// against the current insert before writing a single live ChanMapping.
static void replace_pin_plane (Json const& a, Insert const& fx, PinState& next, DataType type) {
    auto count=next.in.size ();
    auto ni=fx->natural_input_streams ().get (type), no=fx->natural_output_streams ().get (type);
    auto inputs=fx->internal_streams ().get (type), outputs=fx->output_streams ().get (type);
    require (a.contains ("instances") && a["instances"].is_number_unsigned () && a["instances"]==count,"incompatible_pins");
    auto field=[&](char const* key, size_t width) -> Json const& {
        require (a.contains (key) && a[key].is_array () && a[key].size ()==width,"incompatible_pins");
        return a[key];
    };
    auto const& in=field ("incoming",count*ni);
    auto const& out=field ("outgoing",count*no);
    auto const& thru=field ("thru",outputs);
    std::set<uint32_t> owned;
    if (type==DataType::MIDI && fx->has_midi_bypass ()) owned.insert (0);
    auto assign=[&](ChanMapping& map, uint32_t pin, Json const& value, bool output, bool direct=false) {
        require (value.is_number_integer (),"invalid_port");
        map.unset (type,pin);
        if (value==-1) return;
        require (value.is_number_unsigned () && value<(output ? outputs : inputs),"invalid_port");
        auto channel=value.get<uint32_t> ();
        if (output || direct) require (owned.insert (output ? channel : pin).second,"pin_conflict");
        map.set (type,pin,channel);
    };
    for (uint32_t pc=0;pc<count;++pc) {
        for (uint32_t i=0;i<ni;++i) assign (next.in[pc],i,in[pc*ni+i],false);
        for (uint32_t i=0;i<no;++i) assign (next.out[pc],i,out[pc*no+i],true);
    }
    for (uint32_t i=0;i<outputs;++i) assign (next.thru,i,thru[i],false,true);
}

#include "pin_memory.inc.h"
#include "key_count.inc.h"

void pin_edit (Json const& a, Strip const& r, Insert const& fx, uint64_t& revision) {
    bool audio_wire=a["op"]=="console.pin" || a["op"]=="console.pin_patch" ||
        ((a["op"]=="console.pin_wire" || a["op"]=="console.pin_map") && a.contains ("type") && a["type"]=="audio");
    require (graph_editable () && (audio_wire || stopped ()),"stop_first");
    require (pin_capable (fx),"incompatible_pins");
    if (a["op"]=="console.pin_ports") return resize_keys (a,r,fx,revision);
    if (a["op"]=="console.pin_memory") return pin_memory (a,r,fx,revision);
    if (a["op"]=="console.pin_key") {
        require (a.contains ("source") && a["source"].is_string (),"invalid_sender");
        auto routes=session.get_routes ();
        for (auto const& source : *routes)
            if (a["source"]==source->id ().to_s () && !source->is_monitor () && !source->is_auditioner ())
                return pin_key (source,r,fx,revision);
        throw Rejected {"invalid_sender"};
    }
    if (a["op"]=="console.pin_send" || a["op"]=="console.pin_mix") {
        require (a.contains ("source") && a["source"].is_string () && a.contains ("in") && a["in"].is_number_unsigned () &&
            a["in"]<fx->sidechain_input_ports ().n_audio (),"invalid_port");
        auto routes=session.get_routes ();
        for (auto const& source : *routes)
            if (a["source"]==source->id ().to_s () && !source->is_monitor () && !source->is_auditioner ())
                return key_history (source,r,fx->id ().to_s (),a["in"].get<uint32_t> (),{},revision,a["op"]=="console.pin_mix");
        throw Rejected {"invalid_sender"};
    }
    if (a["op"]=="console.pin_patch") return patch_sc (a,r,fx,revision);
    PinState previous (fx),next (fx);
    bool wire=a["op"]=="console.pin" || a["op"]=="console.pin_wire";
    bool replace=a["op"]=="console.pin_map";
    DataType kind=DataType::AUDIO;
    if (replace || a["op"]=="console.pin_wire") {
        require (a.contains ("type") && (a["type"]=="audio" || a["type"]=="midi"),"invalid_port");
        if (a["type"]=="midi") kind=DataType::MIDI;
    } else if (wire) {
        require (!a.contains ("type"),"invalid_port");
    }
    uint32_t count=0;
    bool sc=previous.sc;
    if (replace) {
        replace_pin_plane (a,fx,next,kind);
        if (next.same_wiring (previous)) return;
    } else if (wire) {
        auto bounded=[&](char const* field, size_t limit) {
            require (a.contains (field) && a[field].is_number_unsigned () && a[field]<limit,"invalid_port");
            return a[field].get<uint32_t> ();
        };
        require (a.contains ("path") && a["path"].is_string (),"invalid_port");
        auto type=a.value ("path","");
        bool input=type=="in", output=type=="out";
        require (input || output || type=="thru","invalid_port");
        auto pc=bounded ("instance",input || output ? fx->get_count () : 1);
        auto pin=bounded ("pin",input ? fx->natural_input_streams ().get (kind) :
            output ? fx->natural_output_streams ().get (kind) : fx->output_streams ().get (kind));
        bool on=a.contains ("enabled") && a["enabled"]==true;
        require (a.contains ("enabled") && a["enabled"].is_boolean (),"invalid_port");
        auto ch=bounded ("channel",output ? fx->output_streams ().get (kind) : fx->internal_streams ().get (kind));
        auto& m=input ? next.in[pc] : output ? next.out[pc] : next.thru;
        bool valid=false;
        auto old=m.get (kind,pin,&valid);
        if (!on && (!valid || old!=ch)) return;
        if (on && !input) {
            auto dst=output ? ch : pin;
            require (kind!=DataType::MIDI || dst!=0 || !fx->has_midi_bypass (),"pin_conflict");
            for (auto& mapping : next.out) {
                bool mapped=false;
                auto idx=mapping.get_src (kind,dst,&mapped);
                if (mapped) mapping.unset (kind,idx);
            }
            next.thru.unset (kind,dst);
        }
        m.unset (kind,pin);
        if (on) m.set (kind,pin,ch);
        if (next.same_wiring (previous)) return;
    } else if (a["op"]=="console.pin_count") {
        require (a.contains ("count") && a["count"].is_number_unsigned () && a["count"]<=64,"incompatible_pins");
        count=a["count"].get<uint32_t> ();
        require (count<=1 || !is_fluid (fx),"soundfont_duplicate");
        if ((!count && !previous.manual) || (count==fx->get_count () && previous.manual)) return;
        require (!count || (uint64_t (fx->natural_input_streams ().n_total ())+fx->natural_output_streams ().n_total ())*count<=512,"incompatible_pins");
    } else if (a["op"]=="console.pin_sidechain") {
        require (a.contains ("enabled") && a["enabled"].is_boolean (),"invalid_port");
        sc=a["enabled"].get<bool> ();
        if (sc==previous.sc) return;
    } else require (a["op"]=="console.pin_default","invalid_port");
    auto mode=a["op"].get<std::string> ();
    edit ({[this,r,id=fx->id ().to_s (),previous,next,mode,count,sc,audio_wire,
            saved=std::shared_ptr<PinState> ()](double forward) mutable {
        require (graph_editable () && (audio_wire || stopped ()),"stop_first");
        auto target=pin_target (r,id);
        bool clean=!session.dirty ();
        auto original=PinState (target);
        try {
            if (!forward || saved) {
                restore_pins (r,target,forward ? *saved : previous);
            } else {
                if (mode=="console.pin" || mode=="console.pin_wire" || mode=="console.pin_map") {
                    install_wires (target,next);
                    require (next.same_wiring (PinState (target)),"incompatible_pins");
                } else if (mode=="console.pin_count") {
                    set_pin_config (r,target,count,previous.outputs,previous.sinks);
                    require (pin_capable (target) && (!count || target->get_count ()==count),"incompatible_pins");
                } else if (mode=="console.pin_sidechain") {
                    set_sc (r,target,sc);
                } else {
                    PBD::Mutex::Lock lock (session.engine ().process_lock ());
                    target->reset_map ();
                }
                saved=std::make_shared<PinState> (target);
            }
        } catch (...) {
            restore_pins (r,target,original);
            if (clean) session.set_clean ();
            throw;
        }
        if (mode=="console.pin_count" || mode=="console.pin_sidechain") await_graph ();
        session.set_dirty ();
    },0,1,audio_wire},revision);
}
