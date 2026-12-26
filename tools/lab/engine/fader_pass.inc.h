// SPDX-License-Identifier: GPL-3.0-or-later
// Included in Surface. One audio fader or insert per pass. As in
// ARDOUR_UI::set_session, AutomationWatch owns time sampling. Do not write
// control points at GUI refresh times or save an intermediate Write state.
using FaderList = Evoral::ControlList;
struct FaderPass {
    Strip track;
    FxControl control;
    std::string slot;
    std::shared_ptr<FaderList> before;
    AutoState previous;
    std::string mode;
    double manual;
    samplepos_t start;
    bool clean;
    int mixer_index = -1;
    unsigned index () const { return mixer_index>=0 ? unsigned (mixer_index) : control->parameter ().id (); }
    bool hand = false;
    bool touched = false;
    samplepos_t down = 0;
    std::vector<std::pair<samplepos_t,double>> taps {};
};
struct AxisBackup {
    FxControl control;
    std::shared_ptr<FaderList> points;
    double manual;
};
struct FaderBank {
    std::vector<FaderPass> ports;
    std::vector<AxisBackup> siblings;
    bool all = false;
};
std::unique_ptr<FaderBank> fader_pass;

Json fader_progress () const {
    if (!fader_pass) return nullptr;
    auto const& ports=fader_pass->ports;
    auto const& first=ports.front ();
    auto describe = [this] (FaderPass const& p) {
        auto g=p.control;
        Json info {{"track",p.track->id ().to_s ()},{"mode",p.mode},{"start",p.start},
                   {"held",p.hand},{"writing",session.transport_rolling () &&
                   (p.mode=="write" || g->touching ())},{"value",g->get_value ()}};
        if (!p.slot.empty ()) {
            info["slot"]=p.slot;
            info["index"]=p.index ();
            info["unit"]=g->internal_to_interface (g->get_value ());
            info["display"]=g->get_user_string ();
        }
        return info;
    };
    if (!fader_pass->all) return describe (first);
    Json active=Json::array (), indices=Json::array ();
    bool held=false,writing=false;
    for (auto const& p:ports) {
        indices.push_back (p.control->parameter ().id ());
        if (p.touched || p.mode=="write") {
            Json one=describe (p);
            writing=writing || one.at ("writing").get<bool> ();
            held=held || p.hand;
            active.push_back (std::move (one));
        }
    }
    return {{"track",first.track->id ().to_s ()},{"slot",first.slot},{"mode",first.mode},{"start",first.start},
            {"held",held},{"writing",writing},{"value",0.0},{"indices",std::move (indices)},{"ports",std::move (active)}};
}

void start_port (FaderPass& p) {
    auto g=p.control;
    // Touch ensures the playback baseline has initial and final points.
    g->set_automation_state (p.mode=="latch" ? Latch : Touch);
    if (p.mode=="write") {
        // Pannable shares its state across axes. Hold only the selected
        // control for the entire roll so its companion continues to play.
        if (p.mixer_index==3 || p.mixer_index==4) g->start_touch (Temporal::timepos_t (p.start));
        else g->set_automation_state (Write);
    }
}

// Resolve the processor again after remove/undo, never write to stale send controls.
// The main gain has its own existing linear-amplitude pass API.
FxControl mixer_port (Strip const& r,std::string const& slot,unsigned port) const {
    auto chain=visible_chain (r);
    auto it=std::find_if (chain.begin (),chain.end (),[&] (Proc const& row){return row->id ().to_s ()==slot;});
    require (it!=chain.end () && ((*it==r->amp () && port>0 && port<=4) || (port==0 && editable_send (*it))),"unknown_target");
    auto g=strip_param (r,*it,port);
    auto track=std::dynamic_pointer_cast<Track> (r);
    require ((!track || track->freeze_state ()!=Track::Frozen) && fx_editable (nullptr,g)
             && !g->touching () && !g->alist ()->frozen () && !g->alist ()->in_write_pass (),"protected_curve");
    return g;
}

void begin_fader_pass (Json const& a) {
    require (!fader_pass && !capture && !audition && requested_scene < 0 && !armed () &&
             stopped () && !session.config.get_external_sync () && !session.get_play_range () &&
             !session.get_play_loop () && session.transport_sample () +
             2 * session.get_block_size () < session.current_end_sample (), "linear_playback_required");
    require (a.contains ("track") && a["track"].is_string () && a.contains ("mode") && a["mode"].is_string ());
    auto mode = a["mode"].get<std::string> ();
    require (mode == "touch" || mode == "latch" || mode == "write");
    Strip t;
    auto routes=session.get_routes ();
    for (auto const& track : *routes)
        if (a["track"] == track->id ().to_s () && !track->is_monitor () && !track->is_auditioner ()) t = track;
    auto next=std::make_unique<FaderBank> ();
    std::string slot;
    auto prepare=[&] (FxControl g) {
        auto env=g->alist ();
        require ((!slot.empty () || env->time_domain ()==Temporal::AudioTime) &&
                 env->size ()<(slot.empty () ? 32768u : fx_point_limit) &&
                 (env->automation_state ()==Play || (env->automation_state ()==Off && env->empty ())),"protected_curve");
        next->ports.push_back ({t,g,slot,std::make_shared<FaderList> (*env),env->automation_state (),
                     mode,g->get_save_value (),session.transport_sample (),!session.dirty ()});
    };
    if (a.value ("mixer",false)) {
        require (t && t->active () && a.contains ("slot") && a.at ("slot").is_string ()
                 && a.contains ("index") && a.at ("index").is_number_unsigned () && a.at ("index")<=4,"unknown_target");
        slot=a.at ("slot").get<std::string> ();
        const unsigned port=a.at ("index").get<unsigned> ();
        auto g=mixer_port (t,slot,port);
        prepare (g);
        next->ports.front ().mixer_index=int (port);
        if (port==3 || port==4) {
            // Pannable mirrors state changes to all axes, including axes
            // hidden by the current panner. Touch can create two default
            // points, Write can replace a sibling's entire interval.
            auto pan=t->pannable ();
            require (bool (pan),"protected_curve");
            for (auto const& other:{pan->pan_azimuth_control,pan->pan_width_control,pan->pan_elevation_control,
                                   pan->pan_frontback_control,pan->pan_lfe_control}) {
                if (!other || other==g || !other->alist () || (other->flags () & PBD::Controllable::NotAutomatable)) continue;
                auto list=other->alist ();
                require (!list->frozen () && !list->in_write_pass () && !other->touching () &&
                         list->automation_state ()==g->alist ()->automation_state () &&
                         list->size ()<=fx_point_limit && (list->empty () || list->automation_state ()==Play),"protected_pan_axis");
                next->siblings.push_back ({other,std::make_shared<FaderList> (*list),other->get_save_value ()});
            }
        }
    } else if (a.contains ("slot")) {
        require (t && a.at ("slot").is_string () && t->active (),"unknown_effect");
        slot=a.at ("slot").get<std::string> ();
        auto fx=find_effect (t,slot);
        require (fx->enabled (),"unknown_effect");
        next->all=!a.contains ("index");
        if (!next->all) require (a.at ("index").is_number_unsigned () && a.at ("index")<=65535);
        for (auto const& param:strip_controls (fx)) {
            if ((!next->all && a.at ("index")!=param.at ("index")) || param["automation"].is_null ()) continue;
            auto g=insert_control (fx,param["index"].get<unsigned> ());
            if (!g) continue;
            require (!g->touching () && fx_editable (fx,g),"protected_curve");
            prepare (g);
        }
        require (!next->ports.empty (),"protected_curve");
    } else {
        auto audio=std::dynamic_pointer_cast<AudioTrack> (t);
        require (audio && Dubbing::GainBatch::editable_fader (audio), "protected_gain");
        prepare (t->gain_control ());
    }
    attach_master ();
    fader_pass=std::move (next);
    // DAW Lab commits one atomic edit after native thinning. Suppress only
    // these ports' independent per-control mementos. In particular a
    // cancelled pass must not dirty an existing Ardour .history file.
    for (auto& p:fader_pass->ports) p.control->alist ()->set_write_pass_history (false);
    for (auto& p:fader_pass->siblings) p.control->alist ()->set_write_pass_history (false);
    AutomationWatch::instance ().set_session (&session);
    // Touch/Latch on an entire insert must never create data on knobs
    // nobody touches. Activate each one only upon its first actual gesture.
    if (!fader_pass->all || mode=="write")
        for (auto& p:fader_pass->ports) start_port (p);
    auto now = session.engine ().processed_samples ();
    session.request_roll ();
    owner.await ([&] { return session.transport_rolling () ||
        (stopped () && session.engine ().processed_samples () >= now + 6 * session.get_block_size ()); });
}

void touch_fader (Json const& a) {
    require (fader_pass && session.transport_rolling (), "no_fader_pass");
    auto& ports=fader_pass->ports;
    auto& first=ports.front ();
    require (a.contains ("track") && a["track"]==first.track->id ().to_s () &&
             a.contains ("held") && a["held"].is_boolean (),"wrong_fader");
    bool held=a["held"].get<bool> ();
    bool native=a.value ("native",false);
    std::vector<std::pair<FaderPass*,double>> edits;
    std::set<unsigned> seen;
    auto validate=[&] (Json const& idx,Json const& val) {
        require (val.is_number ());
        auto n=&first;
        double value=val.get<double> ();
        if (!first.slot.empty ()) {
            require (a.contains ("slot") && a["slot"]==first.slot && idx.is_number_unsigned () &&
                     idx<=65535 && seen.insert (idx.get<unsigned> ()).second,"wrong_parameter");
            auto it=std::find_if (ports.begin (),ports.end (),[&] (auto const& p) {
                return idx==p.index ();
            });
            require (it!=ports.end (),"wrong_parameter");
            n=&*it;
            if (native) native_value (n->control,value);
            else if (n->mixer_index==2) {
                require (value>=0 && value<=1,"range");
                value=value>=0.5 ? 1. : 0.;
            } else value=parameter_position (n->control,value);
            if (n->mixer_index==3 || n->mixer_index==4) {
                auto pan=n->track->pan_azimuth_control ();
                auto width=n->track->pan_width_control ();
                if (pan && width) {
                    const double edge=std::min (0.5,std::abs (width->get_value ())*0.5);
                    const double reach=std::max (0.,1.-std::abs (2.*pan->get_value ()-1.));
                    value=n->mixer_index==3 ? std::clamp (value,edge,1.-edge) : std::clamp (value,-reach,reach);
                }
            }
        } else require (!a.contains ("slot") && idx.is_null (),"wrong_fader");
        require (std::isfinite (value) && value>=n->control->lower () && value<=n->control->upper (),"range");
        edits.emplace_back (n,value);
    };
    if (a.contains ("indices")) {
        auto const& ids=a.at ("indices");
        require (fader_pass->all && ids.is_array () && !ids.empty () && ids.size ()<=ports.size () &&
                 a.contains ("values") && a["values"].is_array () && a["values"].size ()==ids.size ());
        for (size_t i=0;i<ids.size ();++i) validate (ids[i],a["values"][i]);
    } else {
        require (a.contains ("value"),"wrong_fader");
        validate (a.contains ("index") ? a["index"] : Json (nullptr),a.at ("value"));
    }
    // A native XY pad reports both axes in one datagram batch. Validate
    // everything before arming or mutating any port.
    for (auto const& edit:edits) {
        auto& p=*edit.first;
        if (fader_pass->all && !p.touched && p.mode!="write") start_port (p);
        auto g=p.control;
        double value=edit.second;
        // A very quick click may be coalesced to one release with a value.
        if (!p.hand && p.mode != "write" && !g->touching ()) {
            p.down=session.audible_sample ();
            g->start_touch (Temporal::timepos_t (p.down));
        }
        p.hand = held;
        p.touched = true;
        g->set_value (value, PBD::Controllable::NoGroup);
        if (!held && p.mode != "write") {
            auto up=session.audible_sample ();
            g->stop_touch (Temporal::timepos_t (up));
            // A release-only packet can land entirely between two Watch ticks.
            // Retain these endpoints until after native thinning, which can
            // remove an entire one-tick excursion in the beat domain.
            auto interval=samplecnt_t (std::ceil (session.sample_rate ()*Config->get_automation_interval_msecs ()/1000.));
            if (p.mode=="touch" && !g->desc ().toggled && up>=p.down && up-p.down<=interval && !g->touching ()) {
                if (!p.taps.empty () && p.taps.back ().first==up) p.taps.back ().second=value;
                else if (p.taps.size ()<=fx_point_limit) p.taps.emplace_back (up,value);
            }
        }
    }
}

// Resolve every control before the first write, including during undo
// following processor removal. A missing target must not half-apply a pass.
using PassApply = std::function<void ()>;
using PassPlan = std::function<PassApply (bool)>;
void finish_port (FaderPass* p, bool cancel, std::vector<PassPlan>& plans, bool& failed) {
    auto& watch=AutomationWatch::instance ();
    auto t = p->track;
    auto g = p->control;
    auto env = g->alist ();
    g->stop_touch (Temporal::timepos_t (session.transport_sample ()));
    g->set_automation_state (Play);
    watch.remove_automation_watch (g);
    auto before = p->before;
    auto after = std::make_shared<FaderList> (*env);
    // AutomationWatch can sample at the exact position of the guard
    // inserted by start_touch. ControlList::add then leaves two events on
    // one tick. Keep the sampled value last and preserve the leading edge
    // one tick earlier if there is space. Never reorder distinct times.
    if (!p->slot.empty () && after->size ()<=fx_point_limit &&
        std::adjacent_find (after->begin (),after->end (),[] (auto a,auto b) {
            return a->when==b->when;
        })!=after->end ()) {
        auto clean=std::make_shared<FaderList> (env->parameter (),env->descriptor (),*env);
        auto tick=env->time_domain ()==Temporal::BeatTime
            ? Temporal::timecnt_t (Temporal::Beats (0,1)) : Temporal::timecnt_t (1);
        for (auto it=after->begin ();it!=after->end ();) {
            auto first=*it;
            auto last=first;
            while (++it!=after->end () && (*it)->when==first->when) last=*it;
            if (first->value!=last->value && first->when.samples ()>0) {
                auto lead=first->when.earlier (tick);
                if (clean->empty () || clean->events ().back ()->when<lead)
                    clean->fast_simple_add (lead,first->value);
            }
            clean->fast_simple_add (last->when,last->value);
        }
        after=clean;
    }
    for (auto const& tap:p->taps) {
        if (after->size ()>=(p->slot.empty () ? 32768u : fx_point_limit)) break;
        Temporal::timepos_t at (tap.first);
        if (env->time_domain ()==Temporal::BeatTime) at=Temporal::timepos_t (at.beats ());
        if (after->eval (at)==tap.second || after->editor_add (at,tap.second,true)) continue;
        // A guard already occupies this instant. Preserve it and try
        // the next tick/sample rather than replacing an unrelated knot.
        auto tick=env->time_domain ()==Temporal::BeatTime
            ? Temporal::timecnt_t (Temporal::Beats (0,1)) : Temporal::timecnt_t (1);
        if ((at+tick).samples ()<session.current_end_sample ()) after->editor_add (at+tick,tap.second,true);
    }
    auto previous = p->previous;
    auto manual = p->manual;
    auto slot=p->slot;
    auto param=g->parameter ();
    auto domain=env->time_domain ();
    // Removing and undoing a processor recreates its controls. Never
    // write undo data to the orphaned PluginControl of an earlier instance.
    const auto mixer=p->mixer_index;
    auto restore = [this,t,slot,param,domain,before,after,previous,manual,mixer] (double use_after) {
        FxControl target;
        if (slot.empty ()) {
            require (Dubbing::GainBatch::editable_fader (std::dynamic_pointer_cast<AudioTrack> (t)), "protected_gain");
            target=t->gain_control ();
        } else if (mixer>=0) {
            target=mixer_port (t,slot,unsigned (mixer));
        } else {
            auto fx=find_effect (t,slot);
            target=insert_control (fx,param.id ());
            require (fx_editable (fx,target),"protected_curve");
        }
        require (target->alist ()->time_domain ()==domain,"protected_curve");
        return [this,target,use_after,after,before,previous,manual] {
            target->alist ()->copy_events (use_after ? *after : *before);
            auto state = use_after ? Play : previous;
            target->set_automation_state (state);
            if (state == Off) target->set_value (manual,PBD::Controllable::NoGroup);
            session.set_dirty ();
        };
    };
    // ControlList::operator== compares pointers in the event list. These
    // are deep copies, so compare the actual points including duplicate times.
    bool same = previous == Play && before->size () == after->size () &&
        std::equal (before->begin (), before->end (), after->begin (),
                    [] (Evoral::ControlEvent const* a, Evoral::ControlEvent const* b) {
                        return a->when == b->when && a->value == b->value;
                    });
    bool invalid=after->size ()>=32768 || p->taps.size ()>fx_point_limit;
    if (!slot.empty ()) {
        samplepos_t previous_frame=-1;
        invalid=invalid || after->size ()>fx_point_limit;
        for (auto const* point:after->events ()) {
            auto at=point->when.samples ();
            if (at<=previous_frame || !std::isfinite (point->value)) invalid=true;
            previous_frame=at;
        }

    }
    if (cancel || (!p->touched && p->mode != "write") || after->empty () ||
        invalid || same) {
        // A too-long new list cannot pass the public edit gate. Discard it
        // here while the exact borrowed control is still exclusively held.
        if (invalid && !slot.empty ()) env->copy_events (*before);
        restore (false) ();
        failed=failed || invalid;
    } else {
        plans.emplace_back (std::move (restore));
    }
}

void finish_fader_pass (bool cancel, uint64_t& revision) {
    require (bool (fader_pass), "no_fader_pass");
    stop ();
    auto& watch = AutomationWatch::instance ();
    watch.set_session (nullptr);
    // Non-RT transport stop ends Latch, commits/thins the list and may
    // perform auto-return. Do not copy the curve before that work ends.
    auto now = session.engine ().processed_samples ();
    owner.await ([&] { return stopped () && !session.butler ()->transport_work_requested () &&
        session.engine ().processed_samples () >= now + 2 * session.get_block_size (); });
    auto bank=std::move (fader_pass);
    for (auto& p:bank->ports) p.control->alist ()->set_write_pass_history (true);
    std::vector<PassPlan> plans;
    bool failed=false;
    for (auto& p:bank->ports) {
        if (bank->all && !p.touched && p.mode!="write") continue;
        finish_port (&p,cancel,plans,failed);
    }
    // Restore every companion list while the transport is stopped. The
    // panner intentionally shares its read mode, not its automation data.
    for (auto& p:bank->siblings) {
        auto list=p.control->alist ();
        watch.remove_automation_watch (p.control);
        list->copy_events (*p.points);
        list->set_write_pass_history (true);
        if (list->automation_state ()==Off || list->empty ()) p.control->set_value (p.manual,PBD::Controllable::NoGroup);
    }
    auto apply=[plans] (double use_after) {
        std::vector<PassApply> actions;
        for (auto const& plan:plans) actions.emplace_back (plan (use_after!=0));
        for (auto const& action:actions) action ();
    };
    if (failed || plans.empty ()) {
        if (failed) apply (0);
        if (bank->ports.front ().clean) session.set_clean ();
        require (cancel || !failed,"curve_limit");
        return;
    }
    edit ({apply,0,1},revision);
}
