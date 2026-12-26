// SPDX-License-Identifier: GPL-3.0-or-later
// SessionConfiguration is owned by libardour. Display names follow
// gtk2_ardour/session_option_editor.cc from this fork, not enum ordinals.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/session_option_editor.cc
using Rates=std::map<std::string,Timecode::TimecodeFormat>;
static Rates const& tc_formats () {
    using namespace Timecode;
    static const Rates rates={{"23.976",timecode_23976},{"24",timecode_24},{"24.975",timecode_24976},
        {"25",timecode_25},{"29.97",timecode_2997},{"29.97df",timecode_2997drop},
        {"29.97000",timecode_2997000},{"29.97000df",timecode_2997000drop},
        {"30",timecode_30},{"30df",timecode_30drop},{"59.94",timecode_5994},{"60",timecode_60}};
    return rates;
}
using Headers=std::map<std::string,HeaderFormat>;
static Headers const& media_headers () {
    static const Headers hdr={{"bwf",BWF},{"mbwf",MBWF},{"wav",WAVE},{"w64",WAVE64},{"caf",CAF},
        {"rf64",RF64},{"rf64wav",RF64_WAV},{"flac",FLAC}};
    return hdr;
}
Json session_key () const {
    // Identify each native mode by its relative semitone mask. Keep
    // GTK's registration order in the menu even in another locale.
    static const Json choices=[] {
        Json modes=Json::array ();
        std::set<int> seen;
        for (auto const& pair: MusicalMode::modes_by_tuning) {
            if (pair.first!=TwelveTone || pair.second.type ()!=PitchClass) continue;
            int mask=pair.second.ring_id () & 4095;
            if (DAWLab::mode_for_mask (mask) && seen.insert (mask).second)
                modes.push_back ({{"intervals",mask},{"name",pair.second.name ()}});
        }
        return modes;
    }();
    auto const* k=session.key ();
    if (!k || k->tuning ()!=TwelveTone || k->type ()!=PitchClass || choices.empty ()) return nullptr;
    auto mask=k->ring_id () & 4095;
    if (!DAWLab::mode_for_mask (mask)) return nullptr;
    return {{"root",int (k->root ())},{"intervals",mask},{"modes",choices}};
}
Json properties () const {
    auto const& c=session.config;
    Json cfg={{"transport_fades",c.get_use_transport_fades ()},{"monitor_fades",c.get_use_monitor_fades ()},
        {"region_fades",c.get_use_region_fades ()},{"show_fades",c.get_show_region_fades ()},
        {"number",c.get_track_name_number ()},{"take",c.get_track_name_take ()},{"prefix",c.get_take_name ()},
        {"midi_opaque",c.get_draw_opaque_midi_regions ()},{"count_in",c.get_count_in ()},
        {"frames",session.timecode_frames_per_second ()},{"drop",session.timecode_drop_frames ()},
        {"offset",c.get_timecode_offset () * (c.get_timecode_offset_negative () ? 1 : -1)},
        {"auto_input",c.get_auto_input ()},{"monitor",bool (session.monitor_out ())},
        {"timecode",""},{"file",""},{"bits",c.get_native_file_data_format ()==FormatFloat ? 32 :
        c.get_native_file_data_format ()==FormatInt24 ? 24 : 16}};
    cfg["key"]=session_key ();
    cfg["meterbridge"]={
        {"midi",c.get_show_midi_on_meterbridge ()},
        {"busses",c.get_show_busses_on_meterbridge ()},
        {"master",c.get_show_master_on_meterbridge ()},
        {"rec",c.get_show_rec_on_meterbridge ()},
        {"mute",c.get_show_mute_on_meterbridge ()},
        {"solo",c.get_show_solo_on_meterbridge ()},
        {"monitor",c.get_show_monitor_on_meterbridge ()},
        {"fader",c.get_show_fader_on_meterbridge ()},
        {"name",c.get_show_name_on_meterbridge ()}
    };
    for (auto const& pair:tc_formats ()) if (pair.second==c.get_timecode_format ()) cfg["timecode"]=pair.first;
    for (auto const& pair:media_headers ()) if (pair.second==c.get_native_file_header_format ()) cfg["file"]=pair.first;
    return cfg;
}
void can_change_settings () const {
    require (stopped () && !armed () && !capture && requested_scene<0 && !session.config.get_external_sync (),"stop_first");
}
void settings_edit (Json const& a,uint64_t& revision) {
    can_change_settings ();
    auto& c=session.config;
    auto str=[&a](char const* key){require (a.contains (key) && a[key].is_string ());return a[key].get<std::string> ();};
    if (a["op"]=="session.key") {
        require (a.contains ("root") && a.contains ("intervals") && a["root"].is_number_integer () &&
                 a["intervals"].is_number_integer () && a["root"]>=0 && a["root"]<12 &&
                 a["intervals"]>=1 && a["intervals"]<=4095,"invalid_key");
        auto key=session.key ();
        auto mode=DAWLab::mode_for_mask (a["intervals"].get<int> ());
        require (mode && key && key->tuning ()==TwelveTone && key->type ()==PitchClass,"invalid_key");
        MusicalKey was (*key), next (a["root"].get<int> (),*mode);
        edit ({[this,was,next](double change){
            can_change_settings ();
            session.set_key (new MusicalKey (change ? next : was));
            DAWLab::save_session_key (session);
        },0.,double (was.root ()!=next.root () || was.ring_id ()!=next.ring_id ())},revision);
    } else if (a["op"]=="session.timecode") {
        auto key=str ("format");
        auto const& formats=tc_formats ();
        require (formats.count (key),"invalid_timecode");
        auto was=c.get_timecode_format (), next=formats.at (key);
        edit ({[this,was,next](double change) {
            can_change_settings ();
            session.config.set_timecode_format (change ? next : was);
            session.set_dirty ();
        },0.,double (was!=next)},revision);
    } else if (a["op"]=="session.timecode_offset") {
        require (a.contains ("samples") && a["samples"].is_number_integer ());
        auto const limit=int64_t (session.sample_rate ())*86400;
        require (a["samples"]>=-limit && a["samples"]<=limit,"invalid_timecode");
        auto was=c.get_timecode_offset ()*(c.get_timecode_offset_negative () ? 1 : -1);
        edit ({[this](double v){
            can_change_settings ();
            session.config.set_timecode_offset_negative (v>=0.);
            session.config.set_timecode_offset (static_cast<samplecnt_t> (std::abs (v)));
            session.set_dirty ();
        },double (was),a["samples"].get<double> ()},revision);
    } else if (a["op"]=="session.take_name") {
        auto next=str ("name"),was=c.get_take_name ();
        require (next.empty () || (valid_channel_name (next) && Session::session_name_is_legal (next).empty ()),"invalid_name");
        edit ({[this,was,next](double change){
            can_change_settings ();
            session.config.set_take_name (change ? next : was);
            session.set_dirty ();
        },0.,double (was!=next)},revision);
    } else if (a["op"]=="session.media") {
        auto key=str ("file");
        auto const& hdr=media_headers ();
        require (hdr.count (key) && a.contains ("bits") && a["bits"].is_number_integer ());
        require (a["bits"]==16 || a["bits"]==24 || (a["bits"]==32 && key!="flac"),"media_depth");
        auto oldfile=c.get_native_file_header_format (),file=hdr.at (key);
        auto oldbits=c.get_native_file_data_format (),bits=a["bits"]==16 ? FormatInt16 : a["bits"]==24 ? FormatInt24 : FormatFloat;
        edit ({[this,oldfile,oldbits,file,bits](double change) {
            can_change_settings ();
            auto f=change ? file : oldfile;
            auto b=change ? bits : oldbits;
            // Each setter may reopen the disk writers immediately. Never
            // expose the unsupported intermediate state FLAC + float.
            if (f==FLAC) session.config.set_native_file_data_format (b);
            session.config.set_native_file_header_format (f);
            if (f!=FLAC) session.config.set_native_file_data_format (b);
            session.set_dirty ();
        },0.,double (file!=oldfile || bits!=oldbits)},revision);
    } else {
        require (a["op"]=="session.option" && a.contains ("enabled") && a["enabled"].is_boolean ());
        auto key=str ("key");
        auto flag=[this,&revision,&a](bool old, auto setter){
            edit ({[this,setter](double on){
                can_change_settings ();
                (session.config.*setter)(bool (on));
                session.set_dirty ();
            },double (old),double (a["enabled"].get<bool> ())},revision);
        };
        using C=SessionConfiguration;
        if (key=="transport_fades") flag (c.get_use_transport_fades (),&C::set_use_transport_fades);
        else if (key=="monitor_fades") flag (c.get_use_monitor_fades (),&C::set_use_monitor_fades);
        else if (key=="region_fades") flag (c.get_use_region_fades (),&C::set_use_region_fades);
        else if (key=="show_fades") flag (c.get_show_region_fades (),&C::set_show_region_fades);
        else if (key=="number") flag (c.get_track_name_number (),&C::set_track_name_number);
        else if (key=="take") flag (c.get_track_name_take (),&C::set_track_name_take);
        else if (key=="midi_opaque") flag (c.get_draw_opaque_midi_regions (),&C::set_draw_opaque_midi_regions);
        else if (key=="count_in") flag (c.get_count_in (),&C::set_count_in);
        else if (key=="bridge_midi") flag (c.get_show_midi_on_meterbridge (),&C::set_show_midi_on_meterbridge);
        else if (key=="bridge_busses") flag (c.get_show_busses_on_meterbridge (),&C::set_show_busses_on_meterbridge);
        else if (key=="bridge_master") flag (c.get_show_master_on_meterbridge (),&C::set_show_master_on_meterbridge);
        else if (key=="bridge_rec") flag (c.get_show_rec_on_meterbridge (),&C::set_show_rec_on_meterbridge);
        else if (key=="bridge_mute") flag (c.get_show_mute_on_meterbridge (),&C::set_show_mute_on_meterbridge);
        else if (key=="bridge_solo") flag (c.get_show_solo_on_meterbridge (),&C::set_show_solo_on_meterbridge);
        else if (key=="bridge_monitor") flag (c.get_show_monitor_on_meterbridge (),&C::set_show_monitor_on_meterbridge);
        else if (key=="bridge_fader") flag (c.get_show_fader_on_meterbridge (),&C::set_show_fader_on_meterbridge);
        else if (key=="bridge_name") flag (c.get_show_name_on_meterbridge (),&C::set_show_name_on_meterbridge);
        else throw Rejected {"invalid_setting"};
    }
}
