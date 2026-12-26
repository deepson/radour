// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-14. Based on Editor::bounce_range_selection (GPL-2.0-or-later).
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_ops.cc#L4047-L4266
// Copyright (C) 2005-2006 Taybin Rutkin, 2005-2009 Sampo Savolainen,
// 2005-2018 Paul Davis, 2005 Karsten Wiese, 2006-2015 David Robillard,
// 2007-2012 Carl Hetherington, 2007-2017 Tim Mayberry, 2013-2016 Colin
// Fletcher, 2013-2017 John Emmas and Nick Mainsbridge, 2013-2019 Robin
// Gareus, 2014-2019 Ben Loftis, 2015 André Nusser.

struct Bounce {
    std::string name;
    bool processed;
    bool replace;
};

// Track::bounce_range reads the playlist, including hidden layers, fades
// and region envelopes. Pass no endpoint for dry audio. For processed
// audio, stop before main_outs just like the desktop editor. Validate
// every lane before writing anything, then commit one playlist edit.
void render_ranges (Lanes const& lanes, std::vector<AudioPlan>& plans, Interval span,
                    Bounce const& spec, uint64_t& revision) {
    auto lo=span.first, hi=span.second;
    auto length=hi-lo;
    require (!armed () && length>=64 && lanes.size ()<=32,"clip_bounds");
    require (!spec.name.empty () && spec.name.size ()<=128 && spec.name!="." && spec.name!=".." &&
             spec.name.find_first_not_of (" ")!=std::string::npos &&
             g_utf8_validate (spec.name.c_str (),spec.name.size (),nullptr),"invalid_name");
    for (unsigned char c:spec.name) require (c>=32 && c!=127 && c!='/' && c!='\\',"invalid_name");
    auto film=film_route ();
    uint64_t bytes=0;
    for (auto const& track:lanes) {
        auto n=track->n_channels ().n_audio ();
        require (n>0 && n<=32 && track->id ().to_s ()!=film &&
                 track->freeze_state ()!=Track::Frozen && !track->playlist ()->frozen () &&
                 track->playlist ()->time_domain ()==Temporal::AudioTime,"protected_track");
        if (spec.processed) {
            require (track->bounceable (track->main_outs (),false) &&
                     track->signal_latency ()<length,"incompatible_bounce");
            track->foreach_processor ([] (std::weak_ptr<Processor> const& p) {
                auto fx=std::dynamic_pointer_cast<PluginInsert> (p.lock ());
                require (!fx || !fx->has_sidechain (),"protected_sidechain");
            });
        }
        bytes+=uint64_t (n)*(uint64_t (length)*4+65536);
    }
    require (bytes<fs::space (session.path ()).available,"storage");
    std::vector<AudioClip> parents, children;
    auto until=std::chrono::steady_clock::now ()+270s;
    try {
        for (size_t i=0;i<lanes.size ();++i) {
            auto const& track=lanes[i];
            InterThreadInfo itt;
            auto parent=std::dynamic_pointer_cast<AudioRegion> (track->bounce_range (
                lo,hi,itt,spec.processed ? track->main_outs () : std::shared_ptr<Processor> (),
                false,spec.name,true));
            require (bool (parent),"render_failed");
            parents.push_back (parent);
            require (parent->length_samples ()==length && parent->whole_file () &&
                     parent->n_channels ()==track->n_channels ().n_audio (),"render_duration");
            for (auto const& src:parent->sources ()) {
                auto wav=std::dynamic_pointer_cast<AudioFileSource> (src);
                require (wav && wav->length ().samples ()==length,"short_render");
                auto path=fs::path (wav->path ());
                auto leaf=path.filename ().string ();
                require (!leaf.empty () && leaf.find ('\\')==std::string::npos &&
                         fs::is_regular_file (path),"render_failed");
                rendered_audio[src->id ().to_s ()]=leaf;
            }
            if (spec.replace) {
                PBD::PropertyList props;
                props.add (ARDOUR::Properties::whole_file,false);
                auto copy=std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (parent,props));
                require (copy && !copy->whole_file (),"render_failed");
                children.push_back (copy);
                plans[i].after.push_back ({copy,lo,0});
            }
            require (std::chrono::steady_clock::now ()<until,"analysis_timeout");
        }
    } catch (...) {
        for (auto const& c:children) RegionFactory::map_remove (std::weak_ptr<Region> (c));
        for (auto const& r:parents) {
            RegionFactory::map_remove (std::weak_ptr<Region> (r));
            for (auto const& src:r->sources ()) {
                rendered_audio.erase (src->id ().to_s ());
                src->mark_for_remove ();
            }
        }
        throw;
    }
    if (!spec.replace) {
        // Keep PCM for redo, never unlink the source or register duplicate
        // signal subscriptions. Only whole-file regions appear in Sources.
        edit ({[this,parents=std::move (parents)] (double add) {
            for (auto const& r:parents) r->set_whole_file (add!=0.);
            session.set_dirty ();
        },0,1},revision);
    }
}
