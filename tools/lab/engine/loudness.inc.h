// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (C) 2020 Robin Gareus <robin@gareus.org>
// METER-02. Adapted for the private render worker from LoudnessDialog::analyze
// and display_results in the inherited Ardour 9.8 source.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/loudness_dialog.cc#L435-L477
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/loudness_dialog.cc#L681-L702

Json master_loudness (ExportStatus const& status) const {
    require (status.result_map.size ()==1, "analysis_failed");
    auto p=status.result_map.begin ()->second;
    require (p && p->have_loudness && p->have_dbtp && p->have_lufs_graph &&
             p->width>0 && p->width<=8192, "analysis_unavailable");
    auto lu=[] (float v) {return v>-200.f && std::isfinite (v) ? Json (v) : Json (nullptr);};
    auto db=[] (float v) {return v>0.f && std::isfinite (v) ? Json (accurate_coefficient_to_dB (v)) : Json (nullptr);};
    Json graph=Json::array ();
    for (size_t i=0;i<p->width;++i) {
        graph.push_back (Json::array ({lu (p->lgraph_i[i]),lu (p->lgraph_s[i]),lu (p->lgraph_m[i])}));
    }
    return {{"sample_dbfs",db (p->peak)},{"true_dbtp",db (p->truepeak)},
        {"integrated_lufs",lu (p->integrated_loudness)},{"short_lufs",lu (p->max_loudness_short)},
        {"momentary_lufs",lu (p->max_loudness_momentary)},{"range_lu",lu (p->loudness_range)},
        {"output_db",db (session.master_volume ()->get_value ())},{"graph",std::move (graph)}};
}

void start_delivery (std::unique_ptr<ExportJob> job, samplepos_t start, std::string const& format, unsigned bits) {
    export_result={{"state","running"},{"start",start},{"total",job->frames},{"done",0},{"post",false},
        {"format",format},{"bits",bits},{"files",Json::array ()}};
    delivery=std::move (job);
    if (delivery->handler->do_export ()!=0) {
        delivery->status->abort (true);
        advance_export ();
    }
}

void measure_output (samplepos_t start, samplepos_t end) {
    using F=ExportFormatBase;
    require (verify_mode && session.engine ().current_backend_name ()=="Dummy" &&
             session.wait_for_auto_connect (),"export_destination");
    auto master=session.master_out ();
    require (master && session.master_volume () && master->output () &&
             master->output ()->n_ports ().n_audio ()==2, "stereo_master_required");
    auto job=std::make_unique<ExportJob> ();
    job->frames=end-start;
    auto handler=session.get_export_handler ();
    job->handler=handler;
    job->status=session.get_export_status ();
    auto span=handler->add_timespan ();
    auto channels=handler->add_channel_config ();
    auto filename=handler->add_filename ();
    auto fmt=handler->add_format ();
    // No PCM encoder, no output files and no export normalization.
    fmt->set_sample_format (F::SF_Float);
    fmt->set_sample_rate (F::SR_Session);
    fmt->set_format_id (F::F_None);
    fmt->set_type (F::T_None);
    fmt->set_extension ("wav");
    fmt->set_analyse (true);
    span->set_range (start,end);
    span->set_range_id ("selection");
    span->set_realtime (false);
    span->set_name ("master");
    for (unsigned n=0;n<2;++n) {
        ComparableSharedPtr<PortExportChannel> port (new PortExportChannel);
        port->add_port (master->output ()->audio (n));
        channels->register_channel (port);
    }
    std::shared_ptr<BroadcastInfo> broadcast;
    handler->reset ();
    require (handler->add_export_config (span,channels,fmt,filename,broadcast), "analysis_failed");
    start_delivery (std::move (job),start,"analysis",0);
}

void master_level (Json const& a, uint64_t& revision) {
    auto volume=session.master_volume ();
    require (volume && session.master_out ()->volume_applies_to_output (), "master_position");
    require (a.contains ("db") && a["db"].is_number () && a["db"]>=-40 && a["db"]<=40, "invalid_gain");
    double next=std::clamp<double> (dB_to_coefficient (a["db"].get<float> ()),volume->lower (),volume->upper ());
    edit ({[this,volume] (double v) {
        require (!capture && stopped () && !armed () && requested_scene<0, "stop_first");
        volume->set_value (v,PBD::Controllable::NoGroup);
        require (std::abs (volume->get_value ()-v)<=1e-5, "protected_gain");
        session.set_dirty ();
    },volume->get_value (),next},revision);
}
