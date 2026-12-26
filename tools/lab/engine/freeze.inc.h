// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-14. Native AudioTrack freeze and thaw on the engine owner thread.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_ops.cc#L3971
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/audio_track.cc#L308
static bool frozen_track (Strip const& r) {
    auto t=std::dynamic_pointer_cast<AudioTrack> (r);
    return t && t->freeze_state ()==Track::Frozen;
}

static bool frozen_fader (Strip const& r) {
    auto t=std::dynamic_pointer_cast<AudioTrack> (r);
    return t && t->freeze_includes (t->amp ()->id ());
}

void require_freeze_ready () const {
    require (!armed () && stopped () && !capture && requested_scene<0,"stop_first");
}

void validate_freeze (std::shared_ptr<AudioTrack> const& t) const {
    ready_for_playlist (t);
    require (t->active () && t->playlist ()->n_regions () && !t->rec_enable_control ()->get_value () &&
             t->playlist ()->time_domain ()==Temporal::AudioTime,"protected_track");
    auto channels=t->n_channels ().n_audio ();
    auto start=session.current_start_sample (), end=session.current_end_sample ();
    require (channels>0 && channels<=32 && start>=0 && end>start && end-start>=64 &&
             t->bounceable (t->main_outs (),true) && t->signal_latency ()<end-start,"incompatible_bounce");
    require (uint64_t (channels)*(uint64_t (end-start)*4+65536)<fs::space (session.path ()).available,"storage");
    auto slave=std::dynamic_pointer_cast<SlavableAutomationControl> (t->gain_control ());
    require (!slave || !slave->slaved (),"protected_group_gain");
    // Active sends and connected sidechains are boundaries. Ardour
    // writes everything before the first one, leaving the rest live.
}

void freeze_edit (Strip const& r,bool on,uint64_t& revision) {
    auto t=std::dynamic_pointer_cast<AudioTrack> (r);
    require_freeze_ready ();
    require (t && t->playlist () && t->id ().to_s ()!=film_route (),"protected_track");
    const bool before=frozen_track (r);
    if (before==on) return;
    auto raw=before ? TakeList () : t->playlist ();
    auto rendered=before ? t->playlist () : TakeList ();
    edit ({[this,t,raw,rendered] (double enable) mutable {
        require_freeze_ready ();
        if (enable) {
            require (!frozen_track (t) && t->playlist ()==raw,"stale_playlist");
            if (rendered) {
                require (t->apply_freeze (rendered),"stale_playlist");
            } else {
                validate_freeze (t);
                InterThreadInfo info;
                t->freeze_me (info);
                require (frozen_track (t) && t->playlist ()!=raw,"render_failed");
                auto pl=t->playlist ();
                try {
                    auto contents=pl->region_list ();
                    require (pl->frozen () && contents && contents->size ()==1,"render_failed");
                    auto part=std::dynamic_pointer_cast<AudioRegion> (contents->front ());
                    require (part && part->length_samples ()==session.current_end_sample ()-session.current_start_sample () &&
                             part->n_channels ()==t->n_channels ().n_audio (),"render_duration");
                    for (auto const& src:part->sources ()) {
                        auto wav=std::dynamic_pointer_cast<AudioFileSource> (src);
                        require (wav && wav->length ().samples ()==part->length_samples (),"short_render");
                        auto path=fs::path (wav->path ());
                        require (fs::is_regular_file (path),"render_failed");
                        rendered_audio[src->id ().to_s ()]=path.filename ().string ();
                    }
                } catch (...) {
                    t->unfreeze ();
                    session.playlists ()->suspend_unused (pl);
                    throw;
                }
                rendered=pl;
            }
        } else {
            require (frozen_track (t) && t->playlist ()==rendered && rendered->frozen (),"stale_playlist");
            t->unfreeze ();
            if (!raw) raw=t->playlist ();
            require (t->playlist ()==raw && raw!=rendered,"stale_playlist");
            // Keep the parked render in history only. It must not be a
            // selectable alternate take after thaw or after undo.
            session.playlists ()->suspend_unused (rendered);
        }
        session.set_dirty ();
        await_graph ();
    },double (before),double (on)},revision);
}
