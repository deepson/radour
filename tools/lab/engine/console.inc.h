// SPDX-License-Identifier: GPL-3.0-or-later
// Surface methods. Access routes only on the owner thread. Reorder uses
// the same user-visible list as gtk2_ardour/processor_box.cc.
using Proc = std::shared_ptr<Processor>;
using Strip = std::shared_ptr<Route>;

Route::ProcessorList visible_chain (Strip const& r) const {
    Route::ProcessorList list;
    r->foreach_processor ([&] (std::weak_ptr<Processor> const& p) {
        auto slot = p.lock ();
        if (slot && slot->display_to_user ()) list.push_back (slot);
    });
    return list;
}

std::string destination (std::shared_ptr<IO> io) const {
    auto port = io ? io->nth (0) : nullptr;
    if (!port) return "";
    std::vector<std::string> connections;
    port->get_connections (connections);
    if (connections.empty ()) return "";
    auto name = connections.front ();
    auto pos = name.find (':');
    if (pos != std::string::npos) name.erase (0, pos + 1);
    return name.substr (0, name.find ('/'));
}

bool effect (Proc const& p) const {
    auto fx = std::dynamic_pointer_cast<PluginInsert> (p);
    return fx && fx->plugin () && (!fx->is_instrument () || windows_classes.count (fx->plugin ()->unique_id ()));
}

#include "fx_automation.inc.h"
#include "pins.inc.h"
#include "strict_io.inc.h"
#include "output_count.inc.h"

using PortSettings = std::map<uint32_t,double>;
std::shared_ptr<PortSettings> gesture_ports;

static void native_value (std::shared_ptr<AutomationControl> const& c, double val) {
    auto const& d = c->desc ();
    require (!d.toggled || val == c->lower () || val == c->upper (), "expected_toggle");
    require (!d.integer_step || std::round (val) == val, "expected_integer");
    if (d.enumeration && d.scale_points && !d.scale_points->empty ())
        require (std::any_of (d.scale_points->begin (), d.scale_points->end (),
                 [&] (auto const& pt) {return pt.second == val;}), "expected_choice");
}

static double parameter_position (FxControl const& c, double unit) {
    require (unit>=0 && unit<=1,"range");
    auto const& d=c->desc ();
    double value=d.toggled ? (unit<.5 ? c->lower () : c->upper ()) : c->interface_to_internal (unit);
    if (d.integer_step) value=std::round (value);
    value=std::clamp<double> (value,c->lower (),c->upper ());
    if (d.enumeration && d.scale_points && !d.scale_points->empty ()) {
        auto const& points=*d.scale_points;
        value=std::min_element (points.begin (),points.end (),[value] (auto const& a,auto const& b) {
            return std::abs (a.second-value)<std::abs (b.second-value);
        })->second;
    }
    native_value (c,value);
    return value;
}

static FxControl insert_control (std::shared_ptr<PlugInsertBase> const& fx, uint32_t port) {
    return std::dynamic_pointer_cast<AutomationControl> (fx->control (Evoral::Parameter (PluginAutomation,0,port)));
}

void validate_ports (std::shared_ptr<PlugInsertBase> const& fx, Json const& a,
                     PortSettings& original, PortSettings& after) const {
    require (a.contains ("indices") && a.contains ("values") && a["indices"].is_array () &&
             a["values"].is_array () && !a["indices"].empty () && a["indices"].size () <= 512 &&
             a["indices"].size () == a["values"].size ());
    auto plug = fx->plugin ();
    require (plug->parameter_count () <= 512 && admitted_strip (plug->unique_id ()));
    for (size_t i = 0; i < a["indices"].size (); ++i) {
        auto const& n = a["indices"][i];
        require (n.is_number_unsigned () && n.get<uint64_t> () < plug->parameter_count () && a["values"][i].is_number ());
        auto port = n.get<uint32_t> ();
        require (plug->parameter_is_input (port) && plug->parameter_is_control (port) &&
                 plug->designated_bypass_port () != port && !after.count (port));
        auto c = insert_control (fx,port);
        double value = a["values"][i].get<double> ();
        require (writable (c) && std::isfinite (c->get_value ()) && std::isfinite (value) &&
                 value >= c->lower () && value <= c->upper (), "protected_control");
        native_value (c,value);
        original.emplace (port,c->get_value ());
        after.emplace (port,value);
    }
}

void native_gesture (Strip const& r, std::shared_ptr<PluginInsert> const& fx, Json const& a, uint64_t& revision) {
    PortSettings after, original;
    validate_ports (fx,a,original,after);
    // A knob, an EQ vertex and a preset may start with a single port and add
    // others during the same drag. Preserve the first value touched per port.
    auto before = audition && gesture_ports ? gesture_ports : std::make_shared<PortSettings> ();
    for (auto const& entry : *before) require (after.count (entry.first), "incomplete_gesture");
    before->insert (original.begin (),original.end ());
    if (sampling) gesture_ports = before;
    auto id = fx->id ().to_s ();
    const bool changed = sampling ? (original != after) : (*before != after);
    edit ({[this,r,id,before,after] (double forward) {
        auto target = find_effect (r,id);
        std::vector<std::pair<std::shared_ptr<AutomationControl>,double>> writes;
        for (auto const& p : (forward ? after : *before)) {
            auto c = target->automation_control (Evoral::Parameter (PluginAutomation,0,p.first));
            require (writable (c), "protected_control");
            writes.emplace_back (c,p.second);
        }
        for (auto const& item : writes) item.first->set_value (item.second,PBD::Controllable::NoGroup);
        session.set_dirty ();
    },0,changed ? 1. : 0.},revision);
    if (!sampling) gesture_ports.reset ();
}

Json strip_controls (std::shared_ptr<PlugInsertBase> fx) const {
    auto strip = std::dynamic_pointer_cast<PluginInsert> (fx);
    Json controls = Json::array ();
    auto plug = fx->plugin ();
    for (uint32_t i = 0; i < plug->parameter_count () && controls.size () < 512; ++i) {
        bool ok = false;
        uint32_t port = plug->nth_parameter (i, ok);
        if (!ok || !plug->parameter_is_input (port) || !plug->parameter_is_control (port) ||
            plug->designated_bypass_port () == port) continue;
        Evoral::Parameter param (PluginAutomation, 0, port);
        auto c = insert_control (fx,port);
        if (!c || !std::isfinite (c->get_value ())) continue;
        double unit = c->internal_to_interface (c->get_value ());
        if (!std::isfinite (unit)) continue;
        // gtk2_ardour/processor_box.cc, ProcessorEntry::Control. Slider
        // increments are measured at the bottom of the native range, also
        // for logarithmic controls. RegionFX does not have a mixer strip.
        auto step = [&] (double delta) {
            if (!strip || !std::isfinite (delta) || delta <= 0.) return 0.;
            auto low = c->desc ().lower;
            double distance = std::abs (c->internal_to_interface (low + delta, true) -
                                        c->internal_to_interface (low, true));
            return std::isfinite (distance) ? distance : 0.;
        };
        controls.push_back ({{"index", port}, {"label", plug->describe_parameter (param)},
            {"increments", {step (c->desc ().smallstep), step (c->desc ().largestep)}},
            // RNNoise v1.99 exposes a 0..1 parameter even for its two
            // integer readouts in 10 ms units. Keep automation normalized.
            {"entry_steps",plug->get_info ()->type==VST3 && plug->unique_id ()==voice_uid && c->lower ()==0 && c->upper ()==1 ?
                (port==1 ? 500 : port==2 ? 10 : 0) : 0},
            {"unit", unit}, {"value", c->get_value ()}, {"writable", writable (c)},
            {"min",c->lower ()},{"max",c->upper ()},{"normal",c->normal ()},
            {"toggle",c->desc ().toggled}, {"integer",c->desc ().integer_step},
            {"display",c->get_user_string ()},{"automation",fx_lane (strip,c)}});
    }
    return controls;
}

// HOST-10. Cache labels and physical ranges once per LV2 URI in this
// fixed-rate session. No RDF work while polling live control ports.
mutable std::map<std::string, Json> meter_descriptors;
Json meter_ports (std::shared_ptr<PluginInsert> const& fx) const {
    auto plug = fx->plugin ();
    auto uri = plug->unique_id ();
    if (plug->get_info ()->type != ARDOUR::LV2 || !admitted_insert (uri)) return Json::array ();
    auto it = meter_descriptors.find (uri);
    if (it != meter_descriptors.end ()) return it->second;
    Json list = Json::array ();
    for (uint32_t port = 0; port < plug->parameter_count () && port < 4096 && list.size () < 512; ++port) {
        if (!plug->parameter_is_control (port) || !plug->parameter_is_output (port)) continue;
        ParameterDescriptor d;
        if (plug->get_parameter_descriptor (port,d) != 0 || !std::isfinite (d.lower) || !std::isfinite (d.upper)) continue;
        list.push_back ({{"index",port}, {"label",d.label}, {"min",d.lower}, {"max",d.upper}});
    }
    meter_descriptors[uri] = list;
    return list;
}

// HOST-04. Only visible editors need scalar readback. Read the primary plugin
// instance on libardour's owner thread, as the stock LV2 UI does. A route or
// insert disappearing between refreshes is a normal result. No graph changes,
// UI callbacks, allocations or locks are added to the audio thread.
Json editor_levels (Json const& target, bool graphs) {
    require (target.is_array () && target.size () == 2 && target[0].is_string () && target[1].is_string ());
    auto routes = session.get_routes ();
    for (auto const& r : *routes) {
        if (r->is_monitor () || r->is_auditioner () || target[0] != r->id ().to_s ()) continue;
        for (auto const& p : visible_chain (r)) {
            if (target[1] != p->id ().to_s () || !effect (p)) continue;
            auto fx = std::dynamic_pointer_cast<PluginInsert> (p);
            auto plug = fx->plugin ();
            bool const lv2 = plug->get_info ()->type == ARDOUR::LV2 && admitted_insert (plug->unique_id ());
            bool const vst = plug->get_info ()->type == ARDOUR::VST3 && studio_vst (plug->unique_id ());
            if (!lv2 && !vst) return nullptr;
            Json values = Json::array ();
            for (uint32_t port = 0; port < plug->parameter_count () && port < 4096 && values.size () < 512; ++port) {
                if (!plug->parameter_is_control (port)) continue;
                if (plug->parameter_is_input (port)) {
                    // User-writable controls are synced once per committed revision.
                    auto c = fx->automation_control (Evoral::Parameter (PluginAutomation, 0, port));
                    if (!c || writable (c) || plug->designated_bypass_port () == port) continue;
                } else if (!plug->parameter_is_output (port)) continue;
                auto value = plug->get_parameter (port);
                if (std::isfinite (value)) values.push_back (Json::array ({port,value}));
            }
            Json result {{"route",target[0]}, {"slot",target[1]}, {"uri",plug->unique_id ()}, {"values",values}};
#ifdef VST3_SUPPORT
            if (graphs && vst && studio_vst (plug->unique_id ())->lsp)
                feed.poll (p->id ().to_s (),std::dynamic_pointer_cast<ARDOUR::VST3Plugin> (plug),result);
#endif
            if (graphs && lv2) feed.poll (p->id ().to_s (),std::dynamic_pointer_cast<ARDOUR::LV2Plugin> (plug),result);
            return result;
        }
    }
    return nullptr;
}

// HOST-09. Keep the original plugin identity and processor name. Store the
// optional user caption on the session, keyed by stable insert ID. Removed
// inserts can be reconstituted from XML with that same ID during undo.
std::string insert_label (std::string const& id) const {
    auto node = session.extra_xml ("DAWLabInsertLabels");
    std::string name;
    if (node) node->get_property (("slot-" + id).c_str (),name);
    return name;
}

static constexpr char const* balance_uri="http://ardour.org/plugin/panner_balance";
static constexpr char const* stereo_uri="http://ardour.org/plugin/panner_2in2out";
std::string stereo_mode (Strip const& r) const {
    auto shell=r->panner_shell ();
    if (!shell || shell->bypassed () || !r->pan_azimuth_control ()) return "";
    auto uri=shell->current_panner_uri ();
    return uri==balance_uri ? "balance" : uri==stereo_uri ? "stereo" : "";
}

#include "foldback.inc.h"
#include "sends.inc.h"
#include "port_insert.inc.h"

static char const* meter_tag (MeterPoint point) {
    switch (point) {
        case MeterInput: return "input";
        case MeterPreFader: return "pre";
        case MeterPostFader: return "post";
        case MeterOutput: return "output";
        case MeterCustom: return "custom";
    }
    throw Rejected {"meter_point"};
}

// METER-01. Use the same PeakMeter processors as MixerStrip/LevelMeter.
// Copyright (C) 2013-2019 Robin Gareus, 2014-2016 Paul Davis, 2015-2016 Tim Mayberry.
// Group/same-kind propagation follows MeterStrip::set_meter_type_multi:
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/meter_strip.cc#L981-L999
static auto const& meter_types () {
    static std::pair<MeterType, char const*> const all[] = {
        {MeterPeak, "peak"}, {MeterPeak0dB, "peak0"}, {MeterKrms, "rms"},
        {MeterIEC1DIN, "din"}, {MeterIEC1NOR, "nordic"}, {MeterIEC2BBC, "bbc"},
        {MeterIEC2EBU, "ebu"}, {MeterK20, "k20"}, {MeterK14, "k14"},
        {MeterK12, "k12"}, {MeterVU, "vu"}
    };
    return all;
}

static char const* meter_name (MeterType mode) {
    for (auto const& entry : meter_types ()) if (entry.first == mode) return entry.second;
    return "peak";
}

void change_ballistics (Strip const& r, Json const& a, uint64_t& revision) {
    require (a.contains ("type") && a["type"].is_string () && a.contains ("scope") &&
             a["scope"].is_string (), "meter_type");
    auto scope=a["scope"].get<std::string> ();
    require (scope=="strip" || scope=="group" || scope=="kind" || scope=="all", "meter_type");
    require (scope!="group" || r->route_group (), "no_group");
    auto kind=[] (Strip const& row) {
        if (row->is_master ()) return 4;
        if (std::dynamic_pointer_cast<MidiTrack> (row)) return 2;
        return std::dynamic_pointer_cast<Track> (row) ? 1 : 3;
    };
    for (auto const& entry : meter_types ()) {
        if (a["type"]!=entry.second) continue;
        auto type=entry.first;
        std::vector<std::pair<Strip,MeterType>> original;
        auto routes=session.get_routes ();
        for (auto const& row : *routes) {
            if (row->is_monitor () || row->is_auditioner () || !row->peak_meter ()) continue;
            if (scope=="strip" && row!=r) continue;
            if (scope=="group" && row->route_group ()!=r->route_group ()) continue;
            if (scope=="kind" && kind (row)!=kind (r)) continue;
            if (row->meter_type ()!=type) original.emplace_back (row,row->meter_type ());
        }
        if (original.empty ()) return;
        edit ({[type,original] (double v) {
            for (auto const& item : original) item.first->set_meter_type (v ? type : item.second);
        },0,1},revision);
        return;
    }
    throw Rejected {"meter_type"};
}

void change_meter (Strip const& r, Json const& a, uint64_t& revision) {
    require (a.contains ("all") && a["all"].is_boolean ());
    std::vector<std::pair<Strip,MeterPoint>> original;
    auto routes=session.get_routes ();
    for (auto const& row : *routes) {
        if (row!=r && !a["all"].get<bool> ()) continue;
        if (!row->is_monitor () && !row->is_auditioner () && row->peak_meter ())
            original.emplace_back (row,row->meter_point ());
    }
    require (!original.empty (), "meter_point");
    if (a["op"]=="console.meter_reset") {
        for (auto const& old : original) old.first->peak_meter ()->reset_max ();
        return;
    }
    require (a.contains ("point") && a["point"].is_string (), "meter_point");
    for (auto point : {MeterInput,MeterPreFader,MeterPostFader,MeterOutput,MeterCustom}) {
        if (a["point"] != meter_tag (point)) continue;
        if (std::all_of (original.begin (),original.end (),[&] (auto const& item){ return item.second==point; })) return;
        edit ({[this,point,original] (double v) {
            for (auto const& item : original) {
                item.first->set_meter_point (v ? point : item.second);
                item.first->peak_meter ()->reset_max ();
            }
            // set_meter_point only posts the change to the audio thread.
            // Wait on the owner side until processor visibility and I/O agree.
            auto from=session.engine ().processed_samples ();
            auto cycles=3*session.get_block_size ();
            owner.await ([&] {
                if (session.engine ().processed_samples ()<from+cycles) return false;
                for (auto const& item : original) {
                    if (item.first->peak_meter ()->display_to_user ()!=((v ? point : item.second)==MeterCustom)) return false;
                }
                return true;
            }, "meter change timeout");
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    throw Rejected {"meter_point"};
}

// Ignore port display names and route presentation order. Keep the two
// namespaces separate: port zero of an instrument can carry both types.
using PatchMap = std::map<std::string,std::pair<std::string,uint32_t>>;
struct Patches {
    std::vector<uint32_t> scene_inputs;
    Json internal = Json::array (), from = Json::array (), to = Json::array ();
};
#include "io_plug.inc.h"
Patches connections (Strip const& r, DataType type, PatchMap const& inputs) const {
    Patches result;
    for (uint32_t ch=0; ch<r->n_inputs ().get (type); ++ch) {
        std::vector<std::string> names;
        r->input ()->ports ()->port (type,ch)->get_connections (names);
        for (auto const& name : names) {
            if (type==DataType::MIDI && (name==virtual_port || name==session.engine ().make_port_name_non_relative (virtual_port)))
                result.from.push_back (Json::array ({ch,virtual_port}));
            else if (type==DataType::MIDI && (name==scene_port || name==session.engine ().make_port_name_non_relative (scene_port))) {
                result.from.push_back (Json::array ({ch,scene_port}));
                result.scene_inputs.push_back (ch);
            } else if (name.find (':') != std::string::npos && !session.engine ().port_is_mine (name))
                result.from.push_back (Json::array ({ch,name}));
        }
    }
    for (uint32_t ch=0; ch<r->n_outputs ().get (type); ++ch) {
        std::vector<std::string> names;
        r->output ()->ports ()->port (type,ch)->get_connections (names);
        for (auto const& name : names) {
            auto split = name.find (':');
            if (split != std::string::npos && !session.engine ().port_is_mine (name)) {
                result.to.push_back (Json::array ({ch,name}));
                continue;
            }
            auto it = inputs.find (split == std::string::npos ? name : name.substr (split + 1));
            if (it != inputs.end ())
                result.internal.push_back (Json::array ({ch,it->second.first,it->second.second}));
        }
    }
    std::sort (result.internal.begin (),result.internal.end ());
    return result;
}

#include "midi_filter.inc.h"

Json console () const {
    Json rows = Json::array ();
    auto routes = session.get_routes ();
    PatchMap inputs, midi_inputs;
    for (auto const& row : *routes) {
        if (row->is_monitor () || row->is_auditioner ()) continue;
        for (auto type : {DataType::AUDIO,DataType::MIDI}) {
            auto& ports = type == DataType::AUDIO ? inputs : midi_inputs;
            for (uint32_t i=0; i<row->n_inputs ().get (type); ++i)
                ports.emplace (row->input ()->ports ()->port (type,i)->name (),std::make_pair (row->id ().to_s (),i));
        }
    }
    for (auto const& r : *routes) {
        if (r->is_monitor () || r->is_auditioner () || !r->gain_control ()) continue;
        auto gain = r->gain_control ();
        auto mute = r->mute_control ();
        auto solo = r->solo_control ();
        auto pan = r->pan_azimuth_control ();
        auto width = r->pan_width_control ();
        auto trim = r->n_inputs ().n_audio () && r->trim () && r->trim ()->active () ? r->trim_control () : nullptr;
        Json polarity = Json::array ();
        auto phase = r->phase_control ();
        if (phase && phase->size () <= std::min (std::numeric_limits<double>::digits, std::numeric_limits<unsigned long>::digits)) {
            for (uint32_t i = 0; i < phase->size (); ++i) polarity.push_back (phase->inverted (i));
        }
        auto audio = connections (r,DataType::AUDIO,inputs);
        auto midi = connections (r,DataType::MIDI,midi_inputs);
        auto points=port_processors (r,audio);
        auto freeze=std::dynamic_pointer_cast<AudioTrack> (r);
        Json slots = Json::array ();
        for (auto const& p : visible_chain (r)) {
            auto fx = std::dynamic_pointer_cast<PluginInsert> (p);
            auto pi=std::dynamic_pointer_cast<PortInsert> (p);
            bool fader = p == r->amp ();
            std::string kind = fader ? "fader" : p==r->peak_meter () ? "meter" : fx ? (effect (p) ? "fx" : "instrument") :
                std::dynamic_pointer_cast<Send> (p) ? "send" : pi ? "port" : "processor";
            slots.push_back ({{"id", p->id ().to_s ()}, {"name", p->name ()}, {"kind", kind},
                {"frozen",freeze && freeze->freeze_includes (p->id ())}, {"pins",pin_snapshot (fx)},
                {"aux", aux_snapshot (p)}, {"port_insert",insert_snapshot (pi)}, {"alias", fx ? insert_label (p->id ().to_s ()) : ""},
                {"soundfont",bank_label (fx)}, {"soundfont_missing",missing_sf2 (session,fx)},
                {"uri", fx && fx->plugin () ? fx->plugin ()->unique_id () : ""},
                {"enabled", p->enabled ()}, {"inputs", p->input_streams ().n_audio ()},
                {"outputs", p->output_streams ().n_audio ()},
                {"inline_display",effect (p) && fx->plugin ()->has_inline_display ()},
                {"windows",fx && fx->plugin () && windows_classes.count (fx->plugin ()->unique_id ())!=0},
                {"editor_open",fx && editor_active (p->id ().to_s ())},
                {"instances",fx ? fx->get_count () : 0},
                {"midi_in",p->input_streams ().n_midi ()},{"midi_out",p->output_streams ().n_midi ()},
                {"vst3",fx && fx->plugin () && fx->plugin ()->get_info ()->type==VST3},
                {"latency",fx ? fx->signal_latency () : pi ? pi->effective_latency () : 0},
                {"meters", effect (p) ? meter_ports (fx) : Json::array ()},
                {"controls", effect (p) || is_fluid (fx) ? strip_controls (fx) : mix_lanes (r,p)}});
        }
        auto audio_track=std::dynamic_pointer_cast<AudioTrack> (r);
        auto track=std::dynamic_pointer_cast<Track> (r);
        auto monitor=track ? track->monitoring_control () : nullptr;
        rows.push_back ({{"id", r->id ().to_s ()}, {"name", r->name ()}, {"order", r->presentation_info ().order ()},
            {"comment",r->comment ()}, {"color", r->presentation_info ().color () >> 8}, {"hidden", r->is_hidden ()}, {"active",r->active ()},
            {"port_hints",port_hints (r)},
            {"midi_filter",midi_filter_snapshot (r)},
            {"midi_chase",midi_chase_snapshot (r)}, {"scene_inputs",midi.scene_inputs},
            {"io_processors",points},{"external_in",audio.from}, {"external_out",audio.to}, {"patch",audio.internal},
            {"midi_external_in",midi.from}, {"midi_external_out",midi.to}, {"midi_patch",midi.internal},
            {"midi_inputs",r->n_inputs ().n_midi ()}, {"midi_outputs",r->n_outputs ().n_midi ()}, {"master", r->is_master ()}, {"bus", !std::dynamic_pointer_cast<Track> (r)},
            {"frozen",frozen_track (r)}, {"playlists", take_lists (track)},{"foldback",r->is_foldbackbus ()},{"cue_sends",cue_snapshot (r)},
            {"monitor", monitor ? unsigned (monitor->monitoring_choice ()) : 0u},
            {"monitor_state", monitor ? monitor_lamps (r) : 0u}, {"monitor_writable",writable (monitor)},
            {"midi_track",bool (std::dynamic_pointer_cast<MidiTrack> (r))},
            {"recordable", capture_eligible (audio_track) || midi_eligible (std::dynamic_pointer_cast<MidiTrack> (r))},
            {"record_safe", track && track->rec_safe_control ()->get_value () != 0.},
            {"input", destination (r->input ())}, {"output", destination (r->output ())},
            {"inputs", r->n_inputs ().n_audio ()}, {"outputs", r->n_outputs ().n_audio ()},
            {"gain", gain->get_value ()}, {"max", gain->upper ()}, {"writable", !frozen_fader (r) && manual_gain (gain)},
            {"polarity", polarity}, {"can_solo", r->can_solo ()},
            {"safe", r->solo_safe_control () && r->solo_safe_control ()->solo_safe ()},
            {"isolate", r->solo_isolate_control () && r->solo_isolate_control ()->self_solo_isolated ()},
            {"mute_points",mute ? uint32_t (mute->mute_points ()) : 0u},
            {"implicit_mute",mute && (mute->muted_by_others_soloing () || mute->muted_by_masters ())},
            {"implicit_solo",solo && (solo->soloed_by_others () || solo->soloed_by_masters ())},
            {"mute", mute && mute->muted_by_self ()}, {"solo", solo && solo->self_soloed ()},
            {"trim", trim ? Json (trim->get_value ()) : Json (nullptr)}, {"trim_writable",!frozen_track (r) && writable (trim)},
            {"pan_bypass",r->panner_shell () && r->panner_shell ()->bypassed ()},
            {"stereo_mode",stereo_mode (r)}, {"pan_writable",writable (pan)}, {"width",width ? Json (width->get_value ()) : Json (nullptr)},
            {"width_writable",writable (width)}, {"meter_point",meter_tag (r->meter_point ())},
            {"meter_type",meter_name (r->meter_type ())},
            {"meter_midi", r->peak_meter () ? r->peak_meter ()->input_streams ().n_midi () : 0}, {"meter_channels",r->peak_meter () ? r->peak_meter ()->input_streams ().n_audio () : 0},
            {"pan", pan ? Json (pan->get_value ()) : Json (nullptr)}, {"slots", slots}});
    }
    std::sort (rows.begin (), rows.end (), [] (auto const& a, auto const& b) {
        if (a["master"] != b["master"]) return !a["master"].template get<bool> ();
        if (a["order"] != b["order"]) return a["order"] < b["order"];
        return a["id"] < b["id"];
    });
    return rows;
}

Json strip_peaks (Json& stereo, Json& maxima, Json& monitoring, Json& indicators, Json& activity) const {
    Json data = Json::object ();
    if (!live) return data;
    bool rolling=session.transport_rolling ();
    auto routes = session.get_routes ();
    for (auto const& r : *routes) {
        if (maxima.size () >= 256) break;
        if (r->is_monitor () || r->is_auditioner ()) continue;
        auto id=r->id ().to_s ();
        if (std::dynamic_pointer_cast<Track> (r)) monitoring[id]=monitor_lamps (r);
        auto meter=r->peak_meter ();
        maxima[id]=nullptr;
        if (rolling) data[id]=nullptr;
        if (!meter) continue;
        Json samples=Json::array ();
        r->foreach_processor ([&] (std::weak_ptr<Processor> const& p) {
            if (p.lock ()!=meter) return;
            auto channels=meter->input_streams ();
            float high=-std::numeric_limits<float>::infinity ();
            for (uint32_t i=0; i<channels.n_audio (); ++i)
                high=std::max (high,meter->meter_level (i+channels.n_midi (),MeterMaxPeak));
            if (std::isfinite (high)) maxima[id]=high;
            float top=meter->meter_level (0,MeterMCP);
            if (rolling && std::isfinite (top)) data[id]=top;

            // MeterMCP and channel peaks remain true sample-peak readouts.
            // Read the selected ballistics exactly once per monitor tick,
            // including decay and monitored inputs while transport is idle.
            auto type=r->meter_type ();
            bool secondary=type!=MeterPeak && type!=MeterPeak0dB;
            auto db=[] (float v) { return std::isfinite (v) && v>=-120.f ? Json (v) : Json (nullptr); };
            Json scale=Json::array ();
            for (uint32_t i=0; i<std::min (32u,channels.n_audio ()); ++i) {
                auto k=i+channels.n_midi ();
                samples.push_back (db (meter->meter_level (k,MeterPeak)));
                if (secondary) scale.push_back (db (meter->meter_level (k,type)));
            }
            if (!scale.empty ()) indicators[id]=std::move (scale);
            if (channels.n_midi ()) {
                // MIDI meters are 0..1 activity, not dBFS.
                Json midi=Json::array ();
                for (uint32_t i=0; i<std::min (32u,channels.n_midi ()); ++i)
                    midi.push_back (std::clamp (meter->meter_level (i,MeterPeak),0.f,1.f));
                activity[id]=std::move (midi);
            }
        });
        if (!samples.empty ()) stereo[id]=std::move (samples);
    }
    return data;
}

// Called from the control thread, never the audio callback. Bound the total
// reply below 1.9 MiB. Never put bitmaps in session.status or the MCP log.
Json console_displays () const {
    Json result = Json::object ();
    auto routes = session.get_routes ();
    for (auto const& r : *routes) {
        if (r->is_monitor () || r->is_auditioner () || r->is_hidden ()) continue;
        for (auto const& p : visible_chain (r)) {
            if (result.size () == 8) return result;
            if (!p->enabled () || !effect (p)) continue;
            auto plugin = std::dynamic_pointer_cast<PluginInsert> (p)->plugin ();
            if (!plugin->has_inline_display ()) continue;
            auto surface = plugin->render_inline_display (208, 208);
            if (!surface || !surface->data || surface->width != 208 ||
                surface->height <= 0 || surface->height > 208 || surface->stride != 208 * 4) continue;
            auto raw = g_base64_encode (surface->data, surface->height * surface->stride);
            result[p->id ().to_s ()] = raw;
            g_free (raw);
        }
    }
    return result;
}

// HOST-11. Inline displays belong to the plugin instance, never to the RT
// callback. Render only requested visible inserts and avoid serializing
// identical pixels on every transport tick. Per-slot generations allow a
// client to recover after an evicted or discarded response.
struct DisplayCopy {
    uint64_t generation = 0;
    std::vector<uint8_t> pixels;
};
std::map<std::string,DisplayCopy> display_cache;
uint64_t last_display_generation = 0;
std::vector<uint8_t> display_scratch;
std::string encode_display (std::vector<uint8_t> const& pixels) {
    // Limit the output buffer to the uncompressed size. A noisy image
    // can always fall back to the original BGRA payload.
    display_scratch.resize (pixels.size ());
    uLongf n=pixels.size ();
    bool const packed=compress2 (display_scratch.data (),&n,pixels.data (),pixels.size (),Z_BEST_SPEED)==Z_OK && n+2<pixels.size ();
    auto data=packed ? g_base64_encode (display_scratch.data (),n) : g_base64_encode (pixels.data (),pixels.size ());
    std::string result=packed ? "z:" : "";
    result+=data;
    g_free (data);
    return result;
}
Json console_inline (Json const& requests) {
    require (requests.is_array () && requests.size ()<=3);
    Json result=Json::object ();
    if (capture || session.exporting ()) return result;
    auto routes=session.get_routes ();
    for (auto const& watch:requests) {
        require (watch.is_array () && watch.size ()==3 && watch[0].is_string () &&
                 watch[1].is_string () && watch[2].is_number_unsigned ());
        auto const route=std::find_if (routes->begin (),routes->end (),[&] (auto const& r) {
            return r->id ().to_s ()==watch[0];
        });
        if (route==routes->end () || (*route)->is_monitor () || (*route)->is_auditioner () || (*route)->is_hidden ()) continue;
        auto id=watch[1].get<std::string> ();
        for (auto const& p:visible_chain (*route)) {
            if (id!=p->id ().to_s () || !p->enabled () || !effect (p)) continue;
            auto plugin=std::dynamic_pointer_cast<PluginInsert> (p)->plugin ();
            if (!plugin || !plugin->has_inline_display ()) break;
            auto surface=plugin->render_inline_display (208,208);
            if (!surface || !surface->data || surface->width!=208 || surface->height<=0 ||
                surface->height>208 || surface->stride!=208*4) break;
            size_t bytes=surface->height*surface->stride;
            auto& cache=display_cache[id];
            if (cache.pixels.size ()!=bytes || memcmp (cache.pixels.data (),surface->data,bytes)) {
                cache.pixels.assign (surface->data,surface->data+bytes);
                cache.generation=++last_display_generation;
            }
            if (cache.generation!=watch[2]) {
                result[id]=Json::array ({cache.generation,encode_display (cache.pixels)});
            }
            break;
        }
    }
    while (display_cache.size ()>64) {
        auto stale=std::min_element (display_cache.begin (),display_cache.end (),[] (auto const& x,auto const& y) {
            return x.second.generation<y.second.generation;
        });
        display_cache.erase (stale);
    }
    return result;
}

// The location list can restore a hidden flag and unlock an ordinary
// location. Keep every other class (especially session and transport)
// outside this allow-list, even when it happens to contain IsMark.
static bool configurable_location (Location* l) {
    if (!l) return false;
    auto f = l->flags () & ~Location::IsHidden;
    if (f == (Location::IsMark | Location::IsScene)) {
        return bool (std::dynamic_pointer_cast<MIDISceneChange> (l->scene_change ()));
    }
    return f == Location::IsMark || f == Location::IsRangeMarker ||
           f == (Location::IsMark | Location::IsSection) ||
           f == (Location::IsMark | Location::IsCDMarker) ||
           f == (Location::IsRangeMarker | Location::IsCDMarker) ||
           f == (Location::IsMark | Location::IsCueMarker);
}

static bool ordinary_location (Location* l) {
    return configurable_location (l) && !l->locked () && !l->is_hidden ();
}
static Json location_bbt (samplepos_t sample) {
    auto const b = Temporal::TempoMap::use ()->bbt_at (Temporal::timepos_t (sample));
    return {b.bars,b.beats,b.ticks};
}
Json markers (bool ranges, bool hidden=false) const {
    Json result = Json::array ();
    for (auto loc : session.locations ()->list ()) {
        if (result.size () >= 4096 || loc->is_hidden () != hidden) continue;
        if (hidden) {
            if (!loc->is_mark () && !loc->is_range_marker ()) continue;
            ranges = loc->is_range_marker ();
        } else if (!(ranges ? loc->is_range_marker () : loc->is_mark ())) continue;
        // A section is a point. GTK can cache the following boundary in
        // Location::end(). Never treat that derived value as a range handle.
        auto kind = ranges ? "range" : loc->is_section () ? "section" :
                    loc->is_cd_marker () ? "cd" : loc->is_cue_marker () ? "cue" : "position";
        Json item = {{"id", loc->id ().to_s ()}, {"frame", loc->start_sample ()},
                     {"end", ranges ? loc->end_sample () : loc->start_sample ()},
                     {"kind",kind}, {"name", loc->name ()}, {"editable", ordinary_location (loc)},
                     {"configurable", configurable_location (loc)}, {"locked",loc->locked ()}, {"hidden",hidden}};
        if (auto sc=std::dynamic_pointer_cast<MIDISceneChange> (loc->scene_change ())) {
            item["midi_scene"]={{"channel",sc->channel ()},{"bank",sc->bank ()},{"program",sc->program ()}};
        }
        if (loc->is_cd_marker ()) {
            auto& data = item["cd_info"] = Json::object ();
            for (auto k : {"isrc","performer","composer","scms","preemph"}) {
                auto i = loc->cd_info.find (k);
                if (i != loc->cd_info.end ()) data[k] = i->second;
            }
        }
        item["bbt"] = location_bbt (loc->start_sample ());
        if (ranges) item["end_bbt"] = location_bbt (loc->end_sample ());
        if (loc->is_cue_marker ()) item["cue"] = loc->cue_id () == CueRecord::stop_all ? -1 : loc->cue_id ();
        result.push_back (std::move (item));
    }
    return result;
}

// As in Locations::next_section_iter, each start owns a derived end.
// Update on section edits (including undo), never in the render loop.
void refresh_sections () {
    std::vector<Location*> boundaries;
    for (auto item : session.locations ()->list ()) if (item->is_section ()) boundaries.push_back (item);
    std::stable_sort (boundaries.begin (), boundaries.end (), [] (auto a, auto b) { return a->start () < b->start (); });
    for (size_t i = 0; i < boundaries.size (); ++i) {
        auto last = i + 1 == boundaries.size ();
        boundaries[i]->update_section_end (boundaries[last ? i : i + 1]->start ());
    }
}

// Locations::remove destroys the object. Undo by exact XML (including ID,
// time domain and timestamp), and look it up anew on every history step.
void location_edit (Json const& a, uint64_t& revision) {
    using Temporal::timepos_t;
    auto op = a["op"];
    const bool section = op == "location.section";
    const bool cue = op == "location.cue";
    const bool cd = op == "location.cd";
    const bool typed = section || cue || cd;
    bool add = op == "location.add" || typed;
    Location* l = nullptr;
    if (!add) {
        require (a.contains ("id") && a["id"].is_string ());
        for (auto item : session.locations ()->list ()) {
            if (item->id ().to_s () == a["id"]) { l = item; break; }
        }
        if (op == "location.flag") {
            require (configurable_location (l), "protected_location");
            require (a.contains ("flag") && a.contains ("enabled") && a["enabled"].is_boolean (), "location_flag");
            if (a["flag"] == "cd" || a["flag"] == "section") {
                const bool disc = a["flag"] == "cd";
                require (ordinary_location (l) && !l->is_cue_marker () && !l->scene_change () &&
                         (disc ? !l->is_section () : l->is_mark () && !l->is_cd_marker ()), "location_kind");
                const bool before = disc ? l->is_cd_marker () : l->is_section ();
                const bool after = a["enabled"].get<bool> ();
                if (before == after) return;
                if (after && l->is_mark ()) {
                    for (auto item : session.locations ()->list ()) {
                        if (item == l || !item->is_mark () || item->start_sample () != l->start_sample ()) continue;
                        require (!(disc ? item->is_cd_marker () : item->is_section ()), "duplicate_marker");
                    }
                }
                auto id = l->id ();
                edit ({[this, id, disc] (double v) {
                    auto loc = session.locations ()->get_location_by_id (id);
                    require (ordinary_location (loc), "protected_location");
                    if (disc) loc->set_cd (v != 0., this);
                    else loc->set_section (v != 0.);
                    session.set_dirty ();
                },double (before),double (after)},revision);
                return;
            }
            require (a["flag"] == "hidden" || a["flag"] == "locked", "location_flag");
            const bool lock = a["flag"] == "locked";
            const bool before = lock ? l->locked () : l->is_hidden ();
            const bool after = a["enabled"].get<bool> ();
            if (before == after) return;
            auto id = l->id ();
            edit ({[this, id, lock] (double v) {
                auto loc = session.locations ()->get_location_by_id (id);
                require (configurable_location (loc), "protected_location");
                if (!lock) loc->set_hidden (v != 0., this);
                else if (v) loc->lock ();
                else loc->unlock ();
                session.set_dirty ();
            },double (before),double (after)},revision);
            return;
        }
        require (ordinary_location (l), "protected_location");
    }
    // Persist only the field that was edited. Other metadata can be present
    // in the source session and must survive a flag toggle or an undo.
    if (op == "location.cd_text") {
        require (l && l->is_cd_marker () && a.contains ("key") && a["key"].is_string () &&
                 a.contains ("value") && a["value"].is_string (), "cd_metadata");
        const auto key = a["key"].get<std::string> ();
        const auto text = a["value"].get<std::string> ();
        const bool toggle = key == "scms" || key == "preemph";
        require ((toggle || key == "performer" || key == "composer" || key == "isrc") &&
                 (!toggle || text.empty () || text == "on") && text.size () <= 400 &&
                 g_utf8_validate (text.c_str (),text.size (),nullptr) &&
                 g_utf8_strlen (text.c_str (),text.size ()) <= (key == "isrc" ? 12 : 100) &&
                 std::none_of (text.begin (),text.end (),[] (unsigned char c) { return c < 32; }), "cd_metadata");
        auto it = l->cd_info.find (key);
        auto existed = it != l->cd_info.end ();
        auto before = existed ? it->second : std::string ();
        if (before == text && existed == !text.empty ()) return;
        auto id = l->id ();
        edit ({[this,id,key,before,text,existed] (double v) {
            auto loc = session.locations ()->get_location_by_id (id);
            require (ordinary_location (loc) && loc->is_cd_marker (), "protected_location");
            if (v ? !text.empty () : existed) loc->cd_info[key] = v ? text : before;
            else loc->cd_info.erase (key);
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    std::string name;
    if (add || op == "location.rename") {
        require (a.contains ("name") && a["name"].is_string ());
        name = a["name"].get<std::string> ();
        require (!name.empty () && name.size () <= 512 && name.find_first_not_of (" ") != std::string::npos
                 && std::none_of (name.begin (), name.end (), [] (unsigned char c) { return c < 32; })
                 && g_utf8_validate (name.c_str (), name.size (), nullptr), "invalid_name");
    }
    auto check = [this] (PBD::ID id) {
        auto item = session.locations ()->get_location_by_id (id);
        require (ordinary_location (item), "protected_location");
        return item;
    };
    if (op == "location.midi_scene") {
        require (l && l->is_mark () && !l->is_section () && !l->is_cd_marker () &&
                 !l->is_cue_marker (),"invalid_midi_scene");
        auto number=[&] (char const* key,int lo,int hi) {
            require (a.contains (key) && a[key].is_number_integer () &&
                     a[key]>=lo && a[key]<=hi,"invalid_midi_scene");
            return a[key].get<int> ();
        };
        int channel=number ("channel",0,15);
        int bank=number ("bank",-1,16383);
        int program=number ("program",-1,127);
        auto before=std::dynamic_pointer_cast<MIDISceneChange> (l->scene_change ());
        require (!l->scene_change () || before,"invalid_midi_scene");
        std::shared_ptr<MIDISceneChange> after;
        if (bank>=0 || program>=0) {
            if (before) {
                if (before->channel ()==channel && before->bank ()==bank && before->program ()==program) return;
                // Keep the Ardour scene ID and colour. Replace the object
                // instead of changing the one currently used by the RT reader.
                std::unique_ptr<XMLNode> state (&before->get_state ());
                after=std::make_shared<MIDISceneChange> (*state,0);
                after->set_channel (channel);
                after->set_bank (bank);
                after->set_program (program);
            } else {
                after=std::make_shared<MIDISceneChange> (channel,bank,program);
            }
        } else if (!before) {
            return;
        }
        edit ({[this,check,id=l->id (),before,after] (double v) {
            require (stopped () && !capture && !armed (),"stop_first");
            auto loc=check (id);
            require (loc->is_mark () && !loc->is_section () && !loc->is_cd_marker () &&
                     !loc->is_cue_marker (),"invalid_midi_scene");
            loc->set_scene_change (v ? after : before);
        },0,1},revision);
        return;
    }
    if (op == "location.rename") {
        auto before = l->name ();
        auto id = l->id ();
        if (name != before) edit ({[this, check, id, name, before] (double v) {
            check (id)->set_name (v ? name : before);
            session.set_dirty ();
        }, 0, 1}, revision);
        return;
    }
    std::unique_ptr<Location> fresh;
    if (add || op == "location.move") {
        auto frame = [&] (char const* key) {
            require (a.contains (key) && a[key].is_number_integer () && a[key] >= 0 && a[key] <= session.current_end_sample (), "location_bounds");
            return timepos_t (a[key].get<samplepos_t> ());
        };
        auto start = frame ("start"), end = typed ? start : frame ("end");
        require (end >= start && (add || l->is_mark () == (start == end)), "location_kind");
        auto flags = add ? (start == end ? Location::IsMark : Location::IsRangeMarker) : l->flags ();
        int32_t row = 0;
        if (section) flags = Location::Flags (Location::IsMark | Location::IsSection);
        if (cd) flags = Location::Flags (Location::IsMark | Location::IsCDMarker);
        if (cue) {
            flags = Location::Flags (Location::IsMark | Location::IsCueMarker);
            require (a.contains ("cue") && a["cue"].is_number_integer () && a["cue"] >= -1 &&
                     a["cue"] < TriggerBox::default_triggers_per_box, "invalid_cue_marker");
            row = a["cue"].get<int32_t> ();
            if (row == -1) row = CueRecord::stop_all;
        }
        if (typed || (!add && l->is_mark () && flags != Location::IsMark)) {
            // Location::set quantises to session ticks in a musical session.
            // Compare the actual stored boundary, not the unrounded mouse time.
            auto stored = start;
            stored.set_time_domain (session.time_domain ());
            for (auto item : session.locations ()->list ()) {
                require (item == l || (item->flags () & ~Location::IsHidden) != flags || item->start_sample () != stored.samples (), "duplicate_marker");
            }
        }
        if (!add) {
            auto id = l->id ();
            auto x = l->start (), y = l->is_mark () ? x : l->end ();
            if (start == x && end == y) return;
            edit ({[this, check, id, x, y, start, end] (double v) {
                auto item = check (id);
                // set_start also refreshes MIDISceneChanger's time index.
                if (item->is_scene ()) require (item->set_start (v ? start : x) == 0, "location_move");
                else require (item->set (v ? start : x, v ? end : y) == 0, "location_move");
                if (item->is_section ()) refresh_sections ();
                session.set_dirty ();
            }, 0, 1}, revision);
            return;
        }
        require (session.locations ()->list ().size () < 4096, "location_limit");
        fresh.reset (new Location (session, start, end, name, flags, row));
        l = fresh.get ();
        require (start == end || (l->end () > l->start () && l->length () >= Config->get_range_location_minimum ()), "short_range");
    } else {
        require (op == "location.remove");
    }
    auto id = l->id ();
    auto xml = std::shared_ptr<XMLNode> (&l->get_state ());
    edit ({[this, check, id, xml, refresh=l->is_section ()] (double insert) {
        if (insert) {
            require (!session.locations ()->get_location_by_id (id), "duplicate_location");
            session.locations ()->add (new Location (session, *xml));
        } else {
            session.locations ()->remove (check (id));
        }
        if (refresh) refresh_sections ();
        session.set_dirty ();
    }, double (!add), double (add)}, revision);
}

std::shared_ptr<PluginInsert> find_effect (Strip const& r, std::string const& id) const {
    for (auto const& p : visible_chain (r))
        if (p->id ().to_s () == id && effect (p)) return std::dynamic_pointer_cast<PluginInsert> (p);
    throw Rejected {"unknown_effect"};
}

// HOST-02. ProcessorBox uses Route::add_processors with the desired next
// visible processor (null for the end of the strip). Keep the whole queue
// inside a single graph change and a single history entry.
void insert_queue (Strip const& r,Json const& a,uint64_t& revision) {
    require (graph_editable (), "stop_first");
    require (a.contains ("uris") && a["uris"].is_array () && !a["uris"].empty () &&
             a["uris"].size ()<=16 && a.contains ("target") && a["target"].is_string ());
    auto chain=visible_chain (r);
    require (chain.size ()+a["uris"].size ()<=128,"insert_limit");
    auto target=a["target"].get<std::string> ();
    auto anchor=[this,r,target] () -> Proc {
        if (target=="end") return {};
        for (auto const& p:visible_chain (r)) if (p->id ().to_s ()==target) return p;
        throw Rejected {"unknown_target"};
    };
    (void)anchor ();
    for (auto const& key:a["uris"]) {
        require (key.is_string () && admitted_strip (key.get<std::string> ()),"unsupported_plugin");
    }
    std::vector<std::string> ids;
    Route::ProcessorList fresh;
    for (auto const& key:a["uris"]) {
        auto uri=key.get<std::string> ();
        auto plug=new_effect (session,uri);
        auto p=std::make_shared<PluginInsert> (session,*r,plug);
        ids.push_back (p->id ().to_s ());
        fresh.push_back (p);
    }
    using States=std::vector<std::shared_ptr<XMLNode>>;
    edit ({[this,r,ids,anchor,fresh=std::move (fresh),states=States {}] (double add) mutable {
        require (graph_editable () && (add || stopped ()),"stop_first");
        Route::ProcessorList batch;
        if (add) {
            if (fresh.empty ()) {
                require (states.size ()==ids.size (),"plugin_state");
                for (size_t i=0;i<ids.size ();++i) {
                    auto p=std::make_shared<PluginInsert> (session,*r);
                    p->set_owner (r.get ());
                    require (!p->set_state (*states[i],PBD::Stateful::current_state_version) &&
                             p->id ().to_s ()==ids[i],"plugin_state");
                    batch.push_back (p);
                }
            } else {
                batch=fresh;
            }
            require (!r->add_processors (batch,anchor ()),"incompatible_pins");
            // Route::add_processor activates a fresh insert after the graph
            // was configured. Its plural overload deliberately does not.
            // Recreated inserts already carry their own saved state.
            if (!fresh.empty () && !session.get_bypass_all_loaded_plugins ()) {
                for (auto const& p:batch) p->activate ();
            }
            fresh.clear ();
            states.clear ();
            plugins+=ids.size ();
        } else {
            States restore;
            for (auto const& id:ids) {
                auto p=find_effect (r,id);
                restore.emplace_back (&p->get_state ());
                batch.push_back (p);
            }
            require (!r->remove_processors (batch),"remove_failed");
            states=std::move (restore);
            plugins-=ids.size ();
        }
        await_graph ();
        session.set_dirty ();
    },0,1},revision);
}

// Route::remove_processor calls drop_references, destroying plugin controls.
// Retain the native XML + index, never reuse the detached instance. Resolve
// all later history commands by stable processor ID after reconstitution.
void insert_history (Strip const& r, std::shared_ptr<PluginInsert> first, Placement where,
                     bool adding, uint64_t& revision, int at = -1) {
    auto id = first->id ().to_s ();
    if (!adding) first.reset ();
    edit ({[this,r,id,first,where,xml=std::shared_ptr<XMLNode> (),index=at] (double v) mutable {
        require (graph_editable () && (v || stopped ()), "stop_first");
        if (v) {
            if (first) {
                int rc = index >= 0 ? r->add_processor_by_index (first,index) : r->add_processor (first,where);
                require (!rc, "incompatible_pins");
                first.reset ();
            } else {
                auto p = std::make_shared<PluginInsert> (session,*r);
                p->set_owner (r.get ());
                require (xml && !p->set_state (*xml,PBD::Stateful::current_state_version)
                         && p->id ().to_s () == id, "plugin_state");
                require (!r->add_processor_by_index (p,index,nullptr,false), "incompatible_pins");
            }
            ++plugins;
        } else {
            auto p = find_effect (r,id);
            auto chain = visible_chain (r);
            index = std::distance (chain.begin (),std::find (chain.begin (),chain.end (),p));
            xml.reset (&p->get_state ());
            require (!r->remove_processor (p), "remove_failed");
            --plugins;
        }
        await_graph ();
        session.set_dirty ();
    },double (!adding),double (adding)},revision);
}

// Resolve the visible destination at drop time, never from a cached index.
// An empty part of the strip maps to the end of its user-visible processors.
size_t insertion_index (Route::ProcessorList const& chain, Json const& a) const {
    require (a.contains ("target") && a["target"].is_string (), "invalid_target");
    if (a["target"] == "end") return chain.size ();
    auto pos = std::find_if (chain.begin (),chain.end (),[&] (Proc const& p) {
        return a["target"] == p->id ().to_s ();
    });
    require (pos != chain.end (), "unknown_target");
    return std::distance (chain.begin (),pos);
}

// Moving an insert is one history entry, even when crossing several other
// processors. A remove/undo can replace the native object in the meantime.
void place_effect (Strip const& r, std::string const& id, size_t from, size_t to,
                   uint64_t& revision) {
    if (from == to) return;
    edit ({[this,r,id,from,to] (double v) {
        require (stopped () && requested_scene < 0 && !capture, "stop_first");
        auto desired = visible_chain (r);
        size_t src = v ? from : to, dst = v ? to : from;
        require (std::max (src,dst) < desired.size (), "unknown_target");
        auto fx = std::next (desired.begin (),src);
        require ((*fx)->id ().to_s () == id && (effect (*fx) || editable_send (*fx) || std::dynamic_pointer_cast<PortInsert> (*fx) || *fx==r->peak_meter ()), "unknown_effect");
        auto low = std::next (desired.begin (),std::min (src,dst));
        auto high = std::next (desired.begin (),std::max (src,dst)+1);
        for (auto it = low; it != high; ++it) {
            auto const& p = *it;
            require ((p == r->amp () || p==r->peak_meter () || effect (p) ||
                      editable_send (p) || std::dynamic_pointer_cast<PortInsert> (p)) &&
                     p->input_streams () == p->output_streams () &&
                     p->input_streams () == (*fx)->input_streams (), "incompatible_pins");
        }
        // Rotate only the affected interval, preserving all other slots.
        std::rotate (low,src < dst ? std::next (fx) : fx,high);
        require (r->reorder_processors (desired) == 0, "incompatible_pins");
        owner.await ([&] { return visible_chain (r) == desired; }, "slot order timeout");
        session.set_dirty ();
    },0,1},revision);
}

#include "control_room.inc.h"
#include "routes.inc.h"
#include "patch_bank.inc.h"
#include "bundle_ports.inc.h"
#include "forget.inc.h"
#include "duplicate.inc.h"
#include "vca.inc.h"
#include "groups.inc.h"
#include "switches.inc.h"
#include "playlists.inc.h"
#include "freeze.inc.h"
#include "mix_scenes.inc.h"

void console_edit (Json const& a, uint64_t& revision) {
    if (a.is_object () && a.contains ("op") && a["op"]=="console.windows_refresh") {
        require (load_windows_catalog (),"windows_index");
        return;
    }
    if (a.is_object () && a.contains ("op") && (a["op"]=="console.room" || a["op"]=="console.room_listen" || a["op"]=="console.room_switch" || a["op"]=="console.room_level")) return room_edit (a,revision);
    if (a.is_object () && a.contains ("op") && a["op"]=="console.master_volume") return master_level (a,revision);
    if (a.is_object () && a.contains ("op") && a["op"].is_string () &&
        a["op"].get<std::string> ().rfind ("console.vca_",0)==0) return vca_edit (a,revision);
    if (a.is_object () && a.contains ("op") && a["op"].is_string () &&
        a["op"].get<std::string> ().rfind ("console.mix_",0)==0) return mix_edit (a,revision);
    if (a.is_object () && a.contains ("op") && (a["op"]=="console.group" || a["op"]=="console.ungroup")) return change_links (a,revision);
    if (a.is_object () && a.contains ("op") && a["op"] == "console.reorder") return reorder_channels (a, revision);
    if (a.is_object () && a.contains ("op") && (a["op"] == "console.duplicate" || a["op"] == "console.remove_tracks")) return change_routes (a,revision);
    if (a.is_object () && a.contains ("op") && (a["op"] == "console.create" || a["op"]=="console.create_at" || a["op"]=="device.create_pair")) return add_channels (a, revision);
    if (a.is_object () && a.contains ("op") && a["op"] == "console.playlists") return edit_playlist_set (a, revision);
    require (a.is_object () && a.contains ("op") && a["op"].is_string () && a.contains ("route") && a["route"].is_string ());
    auto routes = session.get_routes ();
    Strip r;
    for (auto const& row : *routes) if (a["route"] == row->id ().to_s ()) r = row;
    require (r && !r->is_monitor () && !r->is_auditioner (), "unknown_route");
    auto number = [&] () {
        require (a.contains ("value") && a["value"].is_number ());
        return a["value"].get<double> ();
    };
    auto flag = [&] () {
        require (a.contains ("enabled") && a["enabled"].is_boolean ());
        return double (a["enabled"].get<bool> ());
    };
    if (a["op"]=="console.windows_editor") {
        require (a.contains ("slot") && a["slot"].is_string () && a.contains ("enabled") && a["enabled"].is_boolean ());
        auto target=find_effect (r,a["slot"].get<std::string> ());
        require (windows_classes.count (target->plugin ()->unique_id ()) && !frozen_track (r),"unsupported_plugin");
        auto scale=a.value ("scale",1.f);
        require (std::isfinite (scale) && scale>=1.f && scale<=4.f);
        show_windows (target,r->name (),a["enabled"].get<bool> (),scale);
        session.set_dirty ();
        return;
    }
    // PortInsert::configure_io resizes the native send and return
    // unconditionally. Never discard a live channel or stored label by
    // changing topology ahead of it. Equal-width reorders are checked
    // separately by place_effect and are safe.
    static std::set<std::string> const reshape={
        "console.insert_chain","console.insert","console.insert_at","console.clone","console.clone_at",
        "console.remove","console.instrument","console.soundfont","console.pin_count","console.pin_sidechain","console.strict_io"
    };
    if (reshape.count (a["op"].get<std::string> ()) ||
        (a["op"]=="console.pin_memory" && a.contains ("mode") && a["mode"]=="recall") ||
        (a["op"]=="console.freeze" && flag ())) {
        for (auto const& p:visible_chain (r)) if (auto pi=std::dynamic_pointer_cast<PortInsert> (p)) {
            auto hints=pi->extra_xml (port_hints_node);
            require (!pi->enabled () && !pi->input ()->connected () && !pi->output ()->connected () &&
                     (!hints || hints->children ().empty ()),"insert_protected");
        }
    }
    if (a["op"]=="console.freeze") return freeze_edit (r,flag ()!=0.,revision);
    if (frozen_track (r)) {
        static std::set<std::string> const allowed={
            "console.mute","console.solo","console.switch","console.safe","console.isolate","console.mute_point",
            "console.monitor","console.pan","console.width","console.patch","console.midi_patch","console.patch_bank","console.gain",
            "console.meter_type","console.meter_reset","console.comment","console.color",
            "device.patch","device.midi_patch","device.input_bank","device.input_bank_checked","device.bundle"
        };
        // A send or a sidechain can split the chain. Live controls after
        // that boundary stay editable. Changing routing or switching the
        // boundary itself would make a retained render unsafe to reuse.
        static std::set<std::string> const live_ops={
            "console.send_gain","console.send_pan","console.value","console.values","console.parameter","console.alias"
        };
        auto op=a["op"].get<std::string> ();
        if (live_ops.count (op) && a.contains ("slot") && a["slot"].is_string ()) {
            auto t=std::dynamic_pointer_cast<AudioTrack> (r);
            bool editable=false;
            r->foreach_processor ([&] (std::weak_ptr<Processor> const& w) {
                if (auto slot=w.lock ()) {
                    if (slot->id ().to_s ()==a["slot"]) editable=!t->freeze_includes (slot->id ());
                }
            });
            require (editable,"frozen_track");
        } else {
            require (allowed.count (op),"frozen_track");
        }
    }
    if (a["op"]=="console.midi_chase") return edit_midi_chase (r,a,revision);
    if (a["op"]=="console.midi_filter") return edit_midi_filter (r,a,revision);
    if (a["op"]=="console.pan_bypass") {
        // The default multichannel panner places signals on a speaker
        // circle even at unity gain. Bypass only a one-to-one delivery.
        auto shell=r->panner_shell ();
        require (shell && !r->is_singleton () && !r->is_foldbackbus (),"incompatible_pins");
        edit ({[this,r](double v) {
            require (stopped () && graph_editable (),"stop_first");
            auto width=r->n_outputs ().n_audio ();
            auto shell=r->panner_shell ();
            require (shell && width>2 && width<=32 && r->main_outs () &&
                     r->main_outs ()->input_streams ().n_audio ()==width,"incompatible_pins");
            shell->set_bypassed (v!=0.);
            session.set_dirty ();
        },double (shell->bypassed ()),flag ()},revision);
        return;
    }
    if (a["op"]=="console.output_count") return output_count (a,r,revision);
    if (a["op"]=="console.strict_io") return strict_audio (r,flag ()!=0.,revision);
    if (a["op"]=="console.foldback") return assign_foldback (r,a,revision);
    if (a["op"]=="console.foldback_mix") return set_cue_mix (r,a,revision);
    if (a["op"]=="console.active") {
        require (stopped () && !capture && !armed () && requested_scene<0,"stop_first");
        require (r->can_solo () && !r->is_singleton (),"unknown_route");
        return edit ({[this,r] (double v) {
            require (stopped () && !capture && !armed () && requested_scene<0,"stop_first");
            r->set_active (v!=0,r->route_group ().get ());
            require (r->active ()==(v!=0),"unknown_route");
            await_graph ();
        },double (r->active ()),flag ()},revision);
    }
    auto control = [&] (std::shared_ptr<AutomationControl> c, double v) {
        require (writable (c) && std::isfinite (v) && v >= c->lower () && v <= c->upper (), "protected_control");
        edit ({[this, c] (double n) {
            require (writable (c), "protected_control");
            c->set_value (n, PBD::Controllable::NoGroup);
            session.set_dirty ();
        }, c->get_value (), v}, revision);
    };
    if (a["op"] == "console.meter_type") return change_ballistics (r,a,revision);
    if (a["op"] == "console.monitor") return monitor_choice (r,a,revision);
    if (a["op"] == "console.mute_point") return mute_point (r,a,flag ()!=0.,revision);
    if (a["op"] == "console.switch") return scoped_switch (r,a,flag ()!=0.,revision);
    if (a["op"] == "console.playlist") {
        return edit_playlist (std::dynamic_pointer_cast<Track> (r),a,revision);
    } else if (a["op"] == "console.meter_point" || a["op"] == "console.meter_reset") {
        return change_meter (r,a,revision);
    } else if (a["op"] == "console.send" || a["op"].get<std::string> ().rfind ("console.send_",0)==0) {
        return edit_aux (r,a,revision);
    } else if (a["op"] == "console.keyboard_link" || a["op"] == "console.scene_link") {
        require (a.contains ("channel") && a["channel"].is_number_unsigned () && a["channel"]<256,"invalid_port");
        return link_midi_source (r,a["channel"].get<uint32_t> (),a["op"]=="console.scene_link",flag (),revision);
    } else if (a["op"]=="device.input_bank" || a["op"]=="device.input_bank_checked") {
        return input_bank (r,a,revision);
    } else if (a["op"] == "device.patch" || a["op"] == "device.midi_patch") {
        DataType type=a["op"]=="device.patch" ? DataType::AUDIO : DataType::MIDI;
        // Device membership is local to this run. No restore from the undo
        // stack or session on startup, just as for the master playback pair.
        require (graph_editable (), "stop_first");
        require (a.contains ("input") && a["input"].is_boolean () && a.contains ("channel") && a["channel"].is_number_unsigned ()
                 && a.contains ("port") && a["port"].is_string ());
        bool input = a["input"], enable = flag ();
        auto io = input ? r->input () : r->output ();
        require (!r->is_master () && a["channel"] < (input ? r->n_inputs () : r->n_outputs ()).get (type), "invalid_port");
        auto src = io->ports ()->port (type,a["channel"].get<uint32_t> ());
        auto name = a["port"].get<std::string> ();
        if (input && type==DataType::MIDI && (name==virtual_port || name==scene_port))
            return link_midi_source (r,a["channel"].get<uint32_t> (),name==scene_port,enable,revision);
        auto ports = physical (input,type);
        if (std::find (ports.begin (),ports.end (),name) == ports.end ())
            ports = app_ports (input, ports,type);
        require (!session.engine ().port_is_mine (name) && std::find (ports.begin (),ports.end (),name) != ports.end (), "invalid_port");
        if (src->connected_to (name) == enable) return;
        if (enable && type==DataType::AUDIO)
            if (auto fx=io_point (r,input,a["channel"].get<uint32_t> ()))
                require (!input && !jack_end (fx)->audio (0)->connected_to (name),"io_fx_connected");
        require (external_patch (io,src,name,enable),"patch_failed");
        port_hint (*r->extra_xml (port_hints_node,true),input,type==DataType::MIDI,
                   a["channel"].get<uint32_t> (),name,enable);
        session.set_dirty ();
        ++revision;
    } else if (a["op"]=="console.io_add" || a["op"]=="console.io_remove" ||
               a["op"]=="console.io_level" || a["op"]=="device.io_patch") {
        edit_io_plug (r,a,revision);
    } else if (a["op"]=="device.forget") {
        forget_device (a,r,revision);
    } else if (a["op"]=="console.port_insert" || a["op"]=="console.port_remove" ||
               a["op"]=="device.insert_enable" || a["op"]=="device.insert_measure") {
        edit_loop (r,a,revision);
    } else if (a["op"]=="device.bundle" || a["op"]=="device.send_pair" || a["op"]=="device.insert_pair") {
        device_bundle (r,a,revision);
    } else if (a["op"]=="console.patch_bank") {
        patch_bank (r,a,revision);
    } else if (a["op"] == "console.patch" || a["op"] == "console.midi_patch") {
        DataType type=a["op"]=="console.patch" ? DataType::AUDIO : DataType::MIDI;
        require (graph_editable (), "stop_first");
        require (a.contains ("target") && a["target"].is_string () && a.contains ("out") && a["out"].is_number_unsigned ()
                 && a.contains ("in") && a["in"].is_number_unsigned ());
        Strip target;
        for (auto const& row : *routes) if (a["target"] == row->id ().to_s ()) target = row;
        require (target && target != r && !r->is_master () && !target->is_monitor () && !target->is_auditioner ()
                 && a["out"] < r->n_outputs ().get (type) && a["in"] < target->n_inputs ().get (type), "invalid_port");
        auto src = r->output ()->ports ()->port (type,a["out"].get<uint32_t> ());
        auto dst = target->input ()->ports ()->port (type,a["in"].get<uint32_t> ());
        auto output_channel=a["out"].get<uint32_t> (), input_channel=a["in"].get<uint32_t> ();
        edit ({[this, r, target, output_channel, input_channel, type] (double v) {
            require (graph_editable (), "stop_first");
            // Undoing channel creation releases JACK ports. Resolve the
            // current endpoints by stable strip and channel on redo.
            require (output_channel<r->n_outputs ().get (type) && input_channel<target->n_inputs ().get (type),"invalid_port");
            auto src=r->output ()->ports ()->port (type,output_channel);
            auto dst=target->input ()->ports ()->port (type,input_channel);
            if (src->connected_to (dst.get ()) == bool (v)) return;
            require (!v || !target->feeds (r), "feedback_loop");
            auto io = r->output ();
            require ((v ? io->connect (src,dst->name ()) : io->disconnect (src,dst->name ())) == 0, "patch_failed");
            owner.await ([&] { return src->connected_to (dst.get ()) == bool (v); }, "port connection timeout");
            await_graph ();
            session.set_dirty ();
        }, double (src->connected_to (dst.get ())), flag (), true}, revision);
    } else if (a["op"] == "console.insert_chain") {
        insert_queue (r,a,revision);
    } else if (a["op"] == "console.insert" || a["op"] == "console.clone" ||
               a["op"] == "console.insert_at" || a["op"] == "console.clone_at") {
        require (graph_editable (), "stop_first");
        auto chain = visible_chain (r);
        require (chain.size () < 128, "insert_limit");
        bool const exact = a["op"] == "console.insert_at" || a["op"] == "console.clone_at";
        require (exact || (a.contains ("post") && a["post"].is_boolean ()));
        int const at = exact ? static_cast<int> (insertion_index (chain,a)) : -1;
        std::string uri;
        std::shared_ptr<PluginInsert> source;
        if (a["op"] == "console.clone" || a["op"] == "console.clone_at") {
            require (a.contains ("slot") && a["slot"].is_string ());
            for (auto const& row : *routes) for (auto const& p : visible_chain (row))
                if (p->id ().to_s () == a["slot"] && effect (p)) source = std::dynamic_pointer_cast<PluginInsert> (p);
            require (bool (source), "unknown_effect");
            uri = source->plugin ()->unique_id ();
        } else {
            require (a.contains ("uri") && a["uri"].is_string ());
            uri = a["uri"].get<std::string> ();
        }
        auto plug = new_effect (session,uri);
        auto fresh = std::make_shared<PluginInsert> (session,*r,plug);
        if (source) {
            for (auto const& param : strip_controls (source)) {
                auto port = param["index"].get<uint32_t> ();
                auto key = Evoral::Parameter (PluginAutomation,0,port);
                auto from = source->automation_control (key);
                auto to = fresh->automation_control (key);
                if (!from || !writable (to)) continue;
                to->set_value (from->get_value (), PBD::Controllable::NoGroup);
                // Copy automation data, never its original list ID. A new
                // insert inherits the destination clock, which can differ
                // from an explicit source time-domain even on this strip.
                auto env=from->alist ();
                auto copy=to->alist ();
                if (!env || !copy) continue;
                auto state=env->automation_state ();
                require (state==Off || state==Play,"protected_curve");
                copy->set_time_domain (env->time_domain ());
                copy->set_interpolation (env->interpolation ());
                if (!env->empty ()) {
                    copy->copy_events (*env);
                    fresh->set_parameter_automation_state (key,state);
                }
            }
        }
        auto where = !exact && a["post"].get<bool> () ? PostFader : PreFader;
        insert_history (r,fresh,where,true,revision,at);
    } else if (a["op"] == "console.color") {
        require (a.contains ("rgb") && a["rgb"].is_number_unsigned () && a["rgb"]<=16777215);
        auto const old=r->presentation_info ().color ();
        auto const color=(a["rgb"].get<uint32_t> ()<<8)|255u;
        if (old==color) return;
        edit ({[this,r,color,old] (double forward) {
            r->presentation_info ().set_color (forward ? color : old);
            session.set_dirty ();
        },0,1},revision);
    } else if (a["op"] == "console.comment") {
        require (a.contains ("text") && a["text"].is_string ());
        auto const text=a["text"].get<std::string> ();
        auto const old=r->comment ();
        require (text.size ()<=16384 && g_utf8_validate (text.c_str (),text.size (),nullptr)
            && std::none_of (text.begin (), text.end (), [] (unsigned char c) { return c<32 && c!='\n' && c!='\t'; }));
        if (old==text) return;
        edit ({[this,r,text,old] (double forward) {
            r->set_comment (forward ? text : old,nullptr);
            session.set_dirty ();
        },0,1},revision);
    } else if (a["op"] == "console.rename") {
        require (requested_scene < 0 && !capture && stopped (), "stop_first");
        require (a.contains ("name") && a["name"].is_string ());
        auto name = a["name"].get<std::string> ();
        auto old = r->name ();
        if (old == name) return;
        require (valid_channel_name (name) && session.io_name_is_legal (name), "invalid_name");
        edit ({[this,r,old,name] (double forward) {
            require (r->set_name (forward ? name : old), "protected_name");
            session.set_dirty ();
        },0,1}, revision);
    } else if (a["op"] == "console.gain") {
        channel_gain (r,number (),revision);
    } else if (a["op"] == "console.panner") {
        require (a.contains ("mode") && (a["mode"]=="balance" || a["mode"]=="stereo"));
        auto mode=stereo_mode (r);
        require (!mode.empty (), "incompatible_pins");
        if (mode==a["mode"]) return;
        auto shell=r->panner_shell ();
        auto pan=r->pan_azimuth_control ();
        auto width=r->pannable ()->pan_width_control;
        require (writable (pan) && writable (width),"protected_control");
        auto p=pan->get_value (), w=width->get_value ();
        auto before=shell->user_selected_panner_uri ();
        std::string after=a["mode"]=="balance" ? balance_uri : stereo_uri;
        edit ({[this,r,before,after,p,w,mode] (double forward) {
            require (stopped () && !capture && requested_scene<0 && !armed (),"stop_first");
            auto shell=r->panner_shell ();
            auto pos=r->pan_azimuth_control ();
            auto span=r->pannable ()->pan_width_control;
            require (!stereo_mode (r).empty () && writable (pos) && writable (span),"protected_control");
            auto target=forward ? after : before;
            auto expected=forward ? (after==balance_uri ? "balance" : "stereo") : mode;
            shell->select_panner_by_uri (target);
            if (stereo_mode (r)!=expected) {
                shell->select_panner_by_uri (forward ? before : after);
                throw Rejected {"incompatible_pins"};
            }
            // Shrink before shifting to avoid the native left/right clamp.
            if (expected=="stereo") span->set_value (0.,PBD::Controllable::NoGroup);
            pos->set_value (p,PBD::Controllable::NoGroup);
            if (expected=="stereo")
                span->set_value (forward ? 2.*std::min (p,1.-p) : w,PBD::Controllable::NoGroup);
            await_graph ();
            session.set_dirty ();
        },0,1},revision);
    } else if (a["op"] == "console.trim") {
        auto trim=r->trim_control ();
        require (r->n_inputs ().n_audio () && r->trim () && r->trim ()->active () && writable (trim), "protected_gain");
        auto v=number ();
        // -20 dB has a float lower bound slightly larger than double 0.1.
        require (v>=0.1 && v<=10.);
        control (trim, std::max<double> (v, trim->lower ()));
    } else if (a["op"] == "console.pan" || a["op"] == "console.width") {
        bool position=a["op"] == "console.pan";
        auto pan=r->pan_azimuth_control ();
        auto width=r->pan_width_control ();
        auto v=number ();
        require (writable (position?pan:width) && pan && v >= (position?0.:-1.) && v <= 1., "protected_control");
        if (width) {
            double p=position?v:pan->get_value ();
            double w=std::abs (position?width->get_value ():v);
            require (w<=2.*std::min (p,1.-p)+1.e-9, "stereo_bounds");
        }
        control (position?pan:width, v);
    } else if (a["op"] == "console.record_safe") {
        auto track=std::dynamic_pointer_cast<Track> (r);
        require (track && !capture && stopped () && !armed (),"protected_track");
        auto safe=track->rec_safe_control ();
        require (writable (safe),"protected_track");
        edit ({[this,track,safe] (double v) {
            require (!capture && stopped () && !armed () && writable (safe) &&
                    (!v || track->can_be_record_safe ()),"protected_track");
            session.set_control (safe,v,PBD::Controllable::NoGroup);
            owner.await ([&] {return bool (safe->get_value ())==bool (v);},"record safe timeout");
            session.set_dirty ();
        },safe->get_value (),flag ()},revision);
    } else if (a["op"] == "console.polarity") {
        auto c = r->phase_control ();
        require (writable (c) && c->size () <= std::min (std::numeric_limits<double>::digits, std::numeric_limits<unsigned long>::digits)
                 && a.contains ("channel") && a["channel"].is_number_unsigned () && a["channel"] < c->size (), "protected_channel");
        auto ch = a["channel"].get<uint32_t> ();
        edit ({[this, c, ch] (double v) {
            require (writable (c) && ch < c->size (), "protected_channel");
            c->set_phase_invert (ch, bool (v));
            session.set_dirty ();
        }, double (c->inverted (ch)), flag ()}, revision);
    } else if (a["op"] == "console.mute" || a["op"] == "console.solo" ||
               a["op"] == "console.isolate" || a["op"] == "console.safe") {
        if ((a["op"]=="console.mute" || a["op"]=="console.solo") &&
            linked_switch (r,a["op"]=="console.solo",flag ()!=0.,revision)) return;
        std::shared_ptr<AutomationControl> c;
        std::function<bool()> state;
        require (a["op"] == "console.mute" || r->can_solo (), "protected_solo");
        if (a["op"] == "console.safe") {
            c = r->solo_safe_control ();
            state = [r] () { return r->solo_safe_control ()->solo_safe (); };
        } else if (a["op"] == "console.isolate") {
            c = r->solo_isolate_control ();
            state = [r] () { return r->solo_isolate_control ()->self_solo_isolated (); };
        } else if (a["op"] == "console.solo") {
            require (!r->is_safe (), "solo_safe");
            c = r->solo_control ();
            state = [r] () { return r->solo_control ()->self_soloed (); };
        } else {
            c = r->mute_control ();
            state = [r] () { return r->mute_control ()->muted_by_self (); };
        }
        require (manual_control (c), "protected_control");
        edit ({[this, c, state] (double v) {
            require (manual_control (c), "protected_control");
            session.set_control (c, v, PBD::Controllable::NoGroup);
            owner.await ([&] { return state () == bool (v); }, "console switch timeout");
            session.set_dirty ();
        }, double (state ()), flag ()}, revision);
    } else {
        require (a.contains ("slot") && a["slot"].is_string ());
        auto old = visible_chain (r);
        auto it = std::find_if (old.begin (), old.end (), [&] (Proc const& p) { return p->id ().to_s () == a["slot"]; });
        if (it!=old.end () && a["op"].get<std::string> ().rfind ("console.curve_",0)==0)
            return edit_fx_lane (a,r,*it,revision);
        if (a["op"]=="console.place" && it!=old.end () && (editable_send (*it) ||
            std::dynamic_pointer_cast<PortInsert> (*it) || *it==r->peak_meter ())) {
            require (stopped () && requested_scene < 0 && !capture,"stop_first");
            size_t from=std::distance (old.begin (),it), to=insertion_index (old,a);
            return place_effect (r,(*it)->id ().to_s (),from,to-(to>from),revision);
        }
        if (a["op"]=="device.pin_patch")
            return device_key (a,pin_target (r,a["slot"].get<std::string> ()),revision);
        if (a["op"]=="console.instrument" || a["op"]=="console.soundfont")
            return change_instrument (r,pin_target (r,a["slot"].get<std::string> ()),a,revision);
        if (a["op"].get<std::string> ().rfind ("console.pin",0)==0)
            return pin_edit (a,r,pin_target (r,a["slot"].get<std::string> ()),revision);
        require (it != old.end (), "unknown_effect");
        auto fx = std::dynamic_pointer_cast<PluginInsert> (*it);
        require (effect (*it) || (is_fluid (fx) && (a["op"]=="console.value" || a["op"]=="console.parameter")),
                 "unknown_effect");
        auto id = fx->id ().to_s ();
        if (a["op"] == "console.alias") {
            require (a.contains ("name") && a["name"].is_string (), "invalid_name");
            auto name = a["name"].get<std::string> ();
            require (name.size ()<=256 && (name.empty () || name.find_first_not_of (" ")!=std::string::npos) &&
                     std::none_of (name.begin (),name.end (),[] (unsigned char c){return c < 32 || c == 127;}) &&
                     g_utf8_validate (name.c_str (),name.size (),nullptr), "invalid_name");
            auto previous = insert_label (id);
            if (previous == name) return;
            edit ({[this,r,id,name,previous] (double forward) {
                find_effect (r,id);
                auto node = session.extra_xml ("DAWLabInsertLabels",true);
                node->set_property (("slot-"+id).c_str (),forward ? name : previous);
                session.set_dirty ();
            },0,1},revision);
        } else if (a["op"] == "console.remove") {
            require (stopped () && requested_scene < 0 && !capture, "stop_first");
            require (!fx->has_sidechain (), "protected_sidechain");
            insert_history (r,fx,PreFader,false,revision);
        } else if (a["op"] == "console.enable") {
            auto c = fx->automation_control (Evoral::Parameter (PluginAutomation, 0, fx->plugin ()->designated_bypass_port ()));
            require (!c || writable (c), "protected_control");
            edit ({[this, r, id] (double v) {
                find_effect (r,id)->enable (v != 0);
                session.set_dirty ();
            }, double (fx->enabled ()), flag ()}, revision);
        } else if (a["op"] == "console.insert_mode") {
            require (stopped () && requested_scene<0 && !capture,"stop_first");
            auto mode=a.value ("mode","");
            require (mode=="play" || mode=="manual","invalid_mode");
            auto dest=mode=="play" ? Play : Off;
            std::map<unsigned,double> previous;
            for (auto const& param:strip_controls (fx)) {
                if (param["automation"].is_null () || param["automation"]["points"].empty () ||
                    param["automation"]["play"]==(dest==Play)) continue;
                previous.emplace (param["index"].get<unsigned> (),param["value"].get<double> ());
            }
            if (previous.empty ()) return;
            edit ({[this,r,id,previous,dest] (double forward) {
                auto plugin=find_effect (r,id);
                std::vector<std::pair<FxControl,double>> ports;
                for (auto const& p:previous) {
                    auto c=insert_control (plugin,p.first);
                    require (fx_editable (plugin,c) && !c->alist ()->empty (),"protected_curve");
                    ports.emplace_back (c,p.second);
                }
                auto state=forward ? dest : (dest==Play ? Off : Play);
                for (auto const& port:ports) {
                    plugin->set_parameter_automation_state (port.first->parameter (),state);
                    if (state==Off) port.first->set_value (port.second,PBD::Controllable::NoGroup);
                }
                session.set_dirty ();
            },0,1},revision);
        } else if (a["op"] == "console.values") {
            native_gesture (r,fx,a,revision);
        } else if (a["op"] == "console.parameter" || a["op"] == "console.value") {
            require (a.contains ("index") && a["index"].is_number_unsigned ());
            if (sampling && fx->plugin ()->get_info ()->type == ARDOUR::LV2) {
                // A gesture must not format every control, automation curve and
                // scale label at the pointer rate. Keep the same admission checks.
                auto plug = fx->plugin ();
                require (a["index"].get<uint64_t> () < plug->parameter_count () && plug->parameter_count () <= 512);
                auto port = a["index"].get<uint32_t> ();
                require (plug->parameter_is_control (port) && plug->parameter_is_input (port) &&
                         plug->designated_bypass_port () != port);
            } else {
                auto params = strip_controls (fx);
                require (std::any_of (params.begin (), params.end (), [&] (Json const& p) { return p["index"] == a["index"]; }));
            }
            auto c = fx->automation_control (Evoral::Parameter (PluginAutomation, 0, a["index"].get<uint32_t> ()));
            auto input = number ();
            bool native = a["op"] == "console.value";
            require (c && std::isfinite (input) && (native || (input >= 0. && input <= 1.)));
            auto port = a["index"].get<uint32_t> ();
            auto val = native ? input : c->interface_to_internal (input);
            if (native) native_value (c,val);
            require (writable (c) && std::isfinite (val) && val >= c->lower () && val <= c->upper (), "protected_control");
            edit ({[this,r,id,port,fluid=is_fluid (fx)] (double v) {
                auto p = fluid ? pin_target (r,id) : find_effect (r,id);
                auto target = p->automation_control (Evoral::Parameter (PluginAutomation,0,port));
                require (writable (target), "protected_control");
                target->set_value (v,PBD::Controllable::NoGroup);
                session.set_dirty ();
            },c->get_value (),val},revision);
        } else if (a["op"] == "console.move" || a["op"] == "console.place") {
            require (stopped () && requested_scene < 0 && !capture, "stop_first");
            size_t const from = std::distance (old.begin (),it);
            size_t to = from;
            if (a["op"] == "console.place") {
                to = insertion_index (old,a);
                if (to > from) --to;
            } else {
                require (a.contains ("before") && a["before"].is_boolean ());
                bool const before = a["before"];
                require (before ? from > 0 : from+1 < old.size (), "unknown_target");
                to = before ? from-1 : from+1;
            }
            place_effect (r,id,from,to,revision);
        } else throw Rejected {"unknown_op"};
    }
}
