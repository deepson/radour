// SPDX-License-Identifier: GPL-3.0-or-later
// EXP-01/02/03/04/05/06/08. The session owner starts and finalizes an
// Ardour job. No GPUI, filesystem or protocol work in the process callback.
// See gtk2_ardour/export_dialog.cc and libs/ardour/export_profile_manager.cc
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/export_profile_manager.cc#L116-L180

struct ExportJob {
    std::shared_ptr<ExportHandler> handler;
    std::shared_ptr<ExportStatus> status;
    fs::path staging;
    std::vector<std::pair<fs::path,unsigned>> paths;
    std::string label;
    Json smf_map;
    samplecnt_t frames=0;
    unsigned rate=0;
    int sample_format=0;
    bool broadcast=false;
    ~ExportJob () {
        handler.reset ();
        // Only ever clean up files created by this job in our private folder.
        if (!staging.empty ()) {
            for (auto const& p:paths) ::unlink (p.first.c_str ());
            ::rmdir (staging.c_str ());
        }
    }
    void publish (Json& result) {
        Json names=Json::array ();
        for (auto const& p:paths) {
            if (p.second==0) {
                // ExportSMFWriter produces one SMF track per MIDI port. A
                // stopped/cancelled or truncated writer must not be published.
                std::ifstream in (p.first,std::ios::binary);
                unsigned char head[22] {};
                in.read (reinterpret_cast<char*> (head),sizeof (head));
                require (in && !memcmp (head,"MThd",4) && !memcmp (head+14,"MTrk",4) &&
                    head[4]==0 && head[5]==0 && head[6]==0 && head[7]==6 && head[8]==0 && head[9]<=1 &&
                    !head[10] && head[11]==1 && (head[12] || head[13]),"short_export");
                uint64_t length=0;
                for (int i=18;i<=21;++i) length=length*256+head[i];
                in.seekg (0,std::ios::end);
                require (length>=4 && in.tellg ()==std::streamoff (22+length),"short_export");
                in.seekg (-3,std::ios::end);
                require (in.get ()==0xff && in.get ()==0x2f && in.get ()==0,"short_export");
                names.push_back (p.first.filename ().string ());
                continue;
            }
            SF_INFO info {};
            std::unique_ptr<SNDFILE,decltype (&sf_close)> in (sf_open (p.first.c_str (),SFM_READ,&info),sf_close);
            require (in && info.frames==frames && info.samplerate==int (rate) && info.channels==int (p.second)
                && (info.format & SF_FORMAT_SUBMASK)==sample_format,"short_export");
            SF_BROADCAST_INFO bwf {};
            if (broadcast) require (sf_command (in.get (),SFC_GET_BROADCAST_INFO,&bwf,sizeof (bwf))==SF_TRUE,"missing_bwf");
            float last[32];
            require (sf_seek (in.get (),frames-1,SEEK_SET)==frames-1 &&
                sf_readf_float (in.get (),last,1)==1 && sf_error (in.get ())==0,"short_export");
            names.push_back (p.first.filename ().string ());
        }
        // Expose an entire stem set at once. Never replace an existing file,
        // symlink or even an empty directory on repeated exports.
        for (unsigned i=1;i<=10000;++i) {
            auto leaf=i==1 ? label : label+"-"+std::to_string (i);
            auto destination=staging.parent_path ()/leaf;
            if (::renameat2 (AT_FDCWD,staging.c_str (),AT_FDCWD,destination.c_str (),RENAME_NOREPLACE)==0) {
                staging.clear ();
                result["folder"]=leaf;
                result["files"]=names;
                if (!smf_map.is_null ()) result["smf_map"]=smf_map;
                return;
            }
            require (errno==EEXIST,"export_destination");
        }
        throw Rejected {"export_destination"};
    }
};
std::unique_ptr<ExportJob> delivery;
Json export_result=nullptr;


#include "loudness.inc.h"

void advance_export (bool cancel=false) {
    if (!delivery) return;
    auto& job=*delivery;
    auto status=job.status;
    if (status->running () && (cancel || windows_host_failed () || native_host_failed ())) status->abort ();
    if (status->running ()) {
        auto done=samplecnt_t (status->processed_samples);
        export_result["done"]=std::max<samplecnt_t> (0,std::min (done,job.frames));
        export_result["post"]=status->active_job!=ExportStatus::Exporting;
        return;
    }
    status->finish (TRS_UI);
    job.handler.reset ();
    owner.await ([&] { return !session.engine ().freewheeling () && stopped (); },"export transport timeout");
    if (windows_host_failed ()) {
        export_result["state"]="failed";
        export_result["reason"]="windows_host_failed";
    } else if (native_host_failed ()) {
        export_result["state"]="failed";
        export_result["reason"]="native_host_failed";
    } else if (status->errors ()) export_result["state"]="failed";
    else if (cancel || status->aborted ()) export_result["state"]="cancelled";
    else {
        try {
            if (export_result["format"]=="analysis") export_result["measurement"]=master_loudness (*status);
            else job.publish (export_result);
            export_result["done"]=job.frames;
            export_result["state"]="finished";
        } catch (Rejected const& e) {
            export_result["state"]="failed";
            export_result["reason"]=e.code;
        }
    }
    delivery.reset ();

}

// MIDI-09. ExportSMFWriter timestamps the messages at the route output
// relative to the selected sample span. Use the same TempoMap conversion
// for the conductor, including a cut in the middle of an existing section.
static Json smf_timing (samplepos_t start, samplepos_t end, std::vector<Strip> const& ports) {
    using namespace Temporal;
    auto map=TempoMap::use ();
    auto origin=timepos_t (start).beats ().to_ticks ();
    auto length=timepos_t (end).beats ().to_ticks ()-origin;
    require (length>0 && map->bartimes ().empty (), "smf_map");
    Json result {{"ticks",length},{"ports",Json::array ()},{"tempos",Json::array ()},{"meters",Json::array ()}};
    for (auto const& r:ports) result["ports"].push_back (r->name ());
    auto tempo=[&] (int64_t tick, Temporal::TempoPoint const& t) {
        auto us=60000000./t.quarter_notes_per_minute ();
        require (!t.actually_ramped () && us>=1 && us<=0xffffff,"smf_map");
        result["tempos"].push_back ({tick,std::llround (us)});
    };
    auto meter=[&] (int64_t tick, Temporal::MeterPoint const& m) {
        auto n=m.divisions_per_bar ();
        auto d=m.note_value ();
        require (n>=1 && n<=255 && std::floor (n)==n && d>=1 && d<=128 &&
                 (unsigned (d) & (unsigned (d)-1))==0,"smf_map");
        result["meters"].push_back ({tick,unsigned (n),unsigned (d)});
    };
    tempo (0,map->tempo_at (timepos_t (start)));
    meter (0,map->meter_at (timepos_t (start)));
    for (auto const& t:map->tempos ()) {
        if (t.time ().samples ()>start && t.time ().samples ()<end) tempo (t.beats ().to_ticks ()-origin,t);
    }
    for (auto const& m:map->meters ()) {
        if (m.time ().samples ()>start && m.time ().samples ()<end) meter (m.beats ().to_ticks ()-origin,m);
    }
    require (result["tempos"].size ()+result["meters"].size ()<=16384, "smf_map");
    return result;
}

void begin_export (Json const& a) {
    using F=ExportFormatBase;
    require (!delivery && !capture && !armed () && stopped () && requested_scene<0 &&
        !session.config.get_external_sync () && !session.engine ().freewheeling (),"stop_first");
    require (a.is_object () && a.contains ("start") && a.contains ("end") && a["start"].is_number_unsigned () &&
        a["end"].is_number_unsigned () && a["start"]<a["end"] && a["end"]<=session.current_end_sample (),"export_range");
    if (!a.contains ("format") || a["format"]!="midi") {
        auto routes=session.get_routes ();
        for (auto const& r:*routes) for (auto const& p:visible_chain (r))
            require (!std::dynamic_pointer_cast<PortInsert> (p) || !p->enabled (),"insert_realtime");
    }
    if (a.contains ("format") && a["format"]=="analysis") {
        return measure_output (a["start"].get<samplepos_t> (),a["end"].get<samplepos_t> ());
    }
    bool const midi=a.contains ("format") && a["format"]=="midi";
    require (midi || (a.contains ("format") && a["format"].is_string () && a.contains ("bits") && a["bits"].is_number_integer () &&
        a.contains ("dither") && a["dither"].is_boolean () && a.contains ("normalize") && a["normalize"].is_boolean () &&
        a.contains ("peak") && a["peak"].is_number () && a["peak"]>=-60 && a["peak"]<=0),"export_format");
    static const std::map<std::string,F::FormatId> formats={{"wav",F::F_WAV},{"bwf",F::F_WAV},{"flac",F::F_FLAC},
        {"aiff",F::F_AIFF},{"caf",F::F_CAF},{"w64",F::F_W64}};
    // Handler requires a format even for pure MIDI. No sndfile sink
    // is created when the channel config only holds PortExportMIDI.
    auto format=midi ? std::string ("wav") : a["format"].get<std::string> ();
    bool dither=!midi && a["dither"].get<bool> ();
    require (midi || (formats.count (format) && (a["bits"]==16 || a["bits"]==24 ||
        (a["bits"]==32 && format!="flac" && !dither))),"export_format");
    auto sample=midi || a["bits"]==32 ? F::SF_Float : a["bits"]==24 ? F::SF_24 : F::SF_16;
    auto extension=format=="bwf" ? "wav" : format;
    require (a.contains ("label") && a["label"].is_string (),"export_name");
    auto label=a["label"].get<std::string> ();
    require (!label.empty () && label.size ()<=96 && label.front ()!='.' && label.front ()!=' ' &&
        label.back ()!=' ' && label.back ()!='.' && label.find_first_of ("/\\:*?\"<>|")==std::string::npos &&
        std::none_of (label.begin (),label.end (),[] (unsigned char c){ return c<32 || c==127; }),"export_name");
    require (a.contains ("routes") && a["routes"].is_array () && a["routes"].size ()<=32,"export_routes");
    std::vector<Strip> selected;
    if (a["routes"].empty ()) {
        require (!midi && bool (session.master_out ()),"export_routes");
        selected.push_back (session.master_out ());
    }
    auto routes=session.get_routes ();
    for (auto const& id:a["routes"]) {
        auto r=std::find_if (routes->begin (),routes->end (),[&] (Strip const& r){ return id==r->id ().to_s (); });
        require (r!=routes->end () && !(*r)->is_auditioner () && !(*r)->is_monitor () &&
            std::find (selected.begin (),selected.end (),*r)==selected.end (),"export_routes");
        selected.push_back (*r);
    }
    auto job=std::make_unique<ExportJob> ();
    auto start=a["start"].get<samplepos_t> ();
    auto end=a["end"].get<samplepos_t> ();
    job->frames=end-start;
    if (midi && a.contains ("smf_type")) job->smf_map=smf_timing (start,end,selected);
    job->label=label;
    job->broadcast=format=="bwf";
    job->rate=session.sample_rate ();
    job->sample_format=sample;
    uint64_t bytes=0;
    for (auto const& r:selected) {
        if (midi) {
            require (r->output () && r->n_outputs ().n_midi ()==1 && r->output ()->midi (0),"export_routes");
            bytes+=65536;
            continue;
        }
        unsigned count=r->n_outputs ().n_audio ();
        require (count>0 && count<=32 && r->output (),"export_routes");
        SF_INFO check {};
        check.channels=count;
        check.samplerate=job->rate;
        check.format=int (formats.at (format))|int (sample);
        require (sf_format_check (&check),"export_format");
        auto size=uint64_t (job->frames)*count*(a["bits"].get<unsigned> ()/8);
        if (extension=="wav" || format=="aiff") require (size<4294901760ULL,"export_too_long");
        bytes+=size+65536;
    }
    auto folder=file.path ().parent_path ()/"export";
    if (::mkdir (folder.c_str (),0700)) require (errno==EEXIST,"export_destination");
    struct stat st {};
    require (!::lstat (folder.c_str (),&st) && S_ISDIR (st.st_mode),"export_destination");
    std::error_code ec;
    auto available=fs::space (folder,ec).available;
    require (!ec && bytes<available,"export_space");
    auto pattern=(folder/".render-XXXXXX").string ();
    require (mkdtemp (&pattern[0]),"export_destination");
    job->staging=pattern;
    require (verify_mode && session.engine ().current_backend_name ()=="Dummy" && session.wait_for_auto_connect (),"export_destination");
    auto handler=session.get_export_handler ();
    job->handler=handler;
    job->status=session.get_export_status ();
    auto span=handler->add_timespan ();
    span->set_range (start,end);
    span->set_range_id ("selection");
    span->set_name ("selection");
    span->set_realtime (false);
    auto fmt=handler->add_format ();
    fmt->set_name ("Studio");
    fmt->set_type (F::T_Sndfile);
    fmt->set_extension (extension);
    fmt->set_format_id (formats.at (format));
    fmt->set_sample_format (sample);
    fmt->set_sample_rate (static_cast<F::SampleRate> (job->rate));
    fmt->set_dither_type (dither ? F::D_Tri : F::D_None);
    fmt->set_normalize (!midi && a["normalize"].get<bool> ());
    if (!midi) fmt->set_normalize_dbfs (a["peak"].get<float> ());
    fmt->set_analyse (false);
    fmt->set_tag (false);
    std::shared_ptr<BroadcastInfo> broadcast;
    if (job->broadcast) {
        broadcast=std::make_shared<BroadcastInfo> ();
        broadcast->set_from_session (session,start);
    }
    unsigned index=0;
    for (auto const& r:selected) {
        auto channels=handler->add_channel_config ();
        // Stable index makes names unique even after path legalization.
        auto name=r->name ();
        if (name.size ()>120) name=r->id ().to_s ();
        channels->set_name (a["routes"].empty () ? label : std::to_string (++index)+"-"+name);
        auto count=midi ? 0u : r->n_outputs ().n_audio ();
        if (midi) {
            ComparableSharedPtr<PortExportMIDI> channel (new PortExportMIDI);
            channel->set_port (r->output ()->midi (0));
            channels->register_channel (channel);
        }
        for (unsigned c=0;c<count;++c) {
            ComparableSharedPtr<PortExportChannel> channel (new PortExportChannel);
            channel->add_port (r->output ()->audio (c));
            channels->register_channel (channel);
        }
        auto filename=handler->add_filename ();
        filename->set_folder (pattern);
        filename->include_timespan=false;
        filename->include_channel_config=true;
        filename->set_channel_config (channels);
        filename->set_timespan (span);
        fs::path path=midi ? filename->get_path (ExportFormatSpecPtr ())+".mid" : filename->get_path (fmt);
        require (path.parent_path ()==job->staging,"export_name");
        job->paths.emplace_back (path,count);
        require (handler->add_export_config (span,channels,fmt,filename,broadcast),"export_format");
    }
    start_delivery (std::move (job),start,midi ? "midi" : format,midi ? 0u : a["bits"].get<unsigned> ());
}
