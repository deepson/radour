// SPDX-License-Identifier: GPL-3.0-or-later
// REG-01, EDIT-07. RegionEditor displays the final included sample. The host
// uses [position,position+length) throughout, including the follow transaction.
AudioClip find_waveform_region (Json const& id) {
    AudioClip r;
    for (auto const& route:*tracks) {
        auto track=std::dynamic_pointer_cast<AudioTrack> (route);
        if (!track || !track->playlist ()) continue;
        auto list=track->playlist ()->region_list ();
        for (auto const& c:*list) if (id==c->id ().to_s ()) {
            require (!r,"shared_playlist");
            r=std::dynamic_pointer_cast<AudioRegion> (c);
        }
    }
    require (bool (r),"unknown_region");
    return r;
}

Json inspect_region (Json const& a, uint64_t revision, bool fx_only) {
    require (!capture && stopped () && requested_scene<0,"stop_first");
    require (a.contains ("region") && a["region"].is_string ());
    auto r=find_waveform_region (a["region"]);
    if (fx_only) return {{"revision",revision},{"region",a["region"]},{"chain",region_slots (r)},{"before_fx",r->fade_before_fx ()}};
    Json files=Json::array (),fx=Json::array ();
    for (uint32_t i=0;i<r->n_channels ();++i) {
        auto src=r->source (i);
        require (!std::dynamic_pointer_cast<SilentFileSource> (src) &&
                 r->start_sample ()+r->length_samples ()<=r->source_length (i).samples (),"invalid_region");
        files.push_back (fs::path (src->name ()).filename ().string ());
    }
    for (size_t i=0;i<r->n_region_fx ();++i) {
        auto processor=r->nth_plugin (i);
        if (processor && processor->plugin ()) fx.push_back (processor->plugin ()->name ());
    }
    NormalBudget progress;
    double peak=r->maximum_amplitude (&progress);
    progress.check ();
    require (std::isfinite (peak) && peak>=0,"analysis_failed");
    return {{"revision",revision},{"region",a["region"]},{"peak",peak},{"files",files},
            {"processors",fx},{"chain",region_slots (r)},{"before_fx",r->fade_before_fx ()}};
}

void property_edit (Json const& a, uint64_t& revision, std::shared_ptr<AudioTrack> track, AudioClip r) {
    using Temporal::timecnt_t;
    using Temporal::timepos_t;
    require (a.contains ("preview_revision") && a["preview_revision"].is_number_unsigned () &&
             a["preview_revision"]==revision,"stale_properties");
    auto sample=[&](char const* field) {
        require (a.contains (field) && a[field].is_number_unsigned () && a[field]<=(1ULL<<48),"clip_frame");
        return a[field].get<samplepos_t> ();
    };
    auto name=a.value ("name","");
    require (!name.empty () && name.size ()<=256 && name.find_first_not_of (" ")!=std::string::npos &&
             g_utf8_validate (name.c_str (),name.size (),nullptr),"invalid_name");
    for (unsigned char c:name) require (c>=32 && c!=127,"invalid_name");
    require (a.contains ("gain") && a["gain"].is_number (),"clip_value");
    float gain=a["gain"].get<float> ();
    require (std::isfinite (gain) && std::abs (gain)<=16,"clip_value");
    for (auto key:{"marked","muted","opaque","before_fx"})
        require (a.contains (key) && a[key].is_boolean ());
    bool marked=a["marked"], muted=a["muted"], opaque=a["opaque"], before_fx=a["before_fx"];
    auto old=r->position_sample (), length=r->length_samples ();
    auto pos=sample ("start"), n=sample ("length"), offset=sample ("offset"), sync=sample ("sync_offset");
    require ((n>=64 || n==length) && n>0 && pos+n<=session.current_end_sample () &&
             (marked ? sync<n : !sync),"clip_bounds");
    for (uint32_t i=0;i<r->n_channels ();++i)
        require (offset+n<=r->source_length (i).samples (),"source_bounds");
    if (r->name ()==name && pos==old && n==length && offset==r->start_sample () &&
        gain==r->scale_amplitude () && muted==r->muted () && opaque==r->opaque () &&
        r->sync_marked ()==marked && (!marked || r->sync_position ().samples ()==pos+sync) &&
        r->fade_before_fx ()==before_fx) return;

    FollowEdits curves;
    prepare_follow (curves,track,{{old,old+std::min (n,length)}},pos-old);
    auto before=std::make_shared<ClipMemory> (r);
    edit ({[this,r,name,old,pos,n,length,offset,marked,sync,gain,muted,opaque,before_fx,before,curves=std::move (curves),after=std::shared_ptr<ClipMemory>{}] (double forward) mutable {
        apply_follow (curves,forward);
        if (!forward) before->restore (r);
        else if (after) after->restore (r);
        else {
            // Shorten first so that changing the offset never runs past EOF.
            RegionCurves lines;
            if (n!=length) lines=RegionCurves (r,0,n);
            if (n<length) r->set_length (timecnt_t (n));
            if (offset!=r->start_sample ()) r->set_start (timepos_t (offset));
            if (old!=pos) r->set_position (timepos_t (pos));
            if (n>length) r->set_length (timecnt_t (n));
            lines.apply ();
            if (!marked) r->clear_sync_position ();
            else {
                r->set_sync_position (timepos_t (pos+sync));
                if (!r->sync_marked () && n>1) {
                    r->set_sync_position (timepos_t (pos+(sync ? 0 : 1)));
                    r->set_sync_position (timepos_t (pos+sync));
                }
            }
            if (r->position_sample ()!=pos || r->length_samples ()!=n || r->start_sample ()!=offset ||
                r->sync_marked ()!=marked || (marked && r->sync_position ().samples ()!=pos+sync)) {
                before->restore (r);
                apply_follow (curves,false);
                require (false,"clip_bounds");
            }
            r->set_name (name);
            r->set_scale_amplitude (gain);
            r->set_muted (muted);
            r->set_opaque (opaque);
            r->set_fade_before_fx (before_fx);
            after=std::make_shared<ClipMemory> (r);
        }
        session.set_dirty ();
    },0,1},revision);
}
