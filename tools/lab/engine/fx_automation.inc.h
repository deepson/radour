// SPDX-License-Identifier: GPL-3.0-or-later
// AUTO-01/03/04/07. Part of Surface, on the command owner thread only.
// The control list always keeps its original time domain. The UI presents
// samples even for a plugin on a beat-time route. Quantize with TempoMap.
using FxControl = std::shared_ptr<AutomationControl>;
using FxEvents = Evoral::ControlList;
static constexpr size_t fx_point_limit = 4096;

bool fx_editable (std::shared_ptr<PluginInsert> const& fx, FxControl const& c) const {
    if (!c || !c->alist () || (c->flags () & PBD::Controllable::NotAutomatable)) return false;
    if (fx && !fx->what_can_be_automated ().count (c->parameter ())) return false;
    auto slave = std::dynamic_pointer_cast<SlavableAutomationControl> (c);
    if (slave && slave->slaved ()) return false;
    auto env = c->alist ();
    auto style = env->interpolation ();
    return (env->automation_state () == Off || env->automation_state () == Play) &&
        env->size () <= fx_point_limit &&
        (style == FxEvents::Linear || style == FxEvents::Logarithmic || style == FxEvents::Discrete || (!fx && style == FxEvents::Exponential));
}

Json fx_lane (std::shared_ptr<PluginInsert> const& fx, FxControl const& c) const {
    if (!fx_editable (fx,c)) return nullptr;
    auto env = c->alist ();
    Json points = Json::array ();
    samplepos_t last = -1;
    if (!env->empty ()) {
        FxEvents local (*env);
        for (auto const* e : local.events ()) {
            auto pos = e->when.samples ();
            auto u = c->internal_to_interface (e->value);
            if (pos <= last || !std::isfinite (u)) return nullptr;
            last = pos;
            points.push_back ({pos, u, e->value});
        }
    }
    return {{"play",env->automation_state () == Play},{"beats",env->time_domain ()==Temporal::BeatTime},
            {"step",env->interpolation ()==FxEvents::Discrete},{"points",std::move (points)}};
}

// A strip fader and the track overlay refer to the SAME GainControl.
// Port 0 on a send still addresses that send. Processor IDs disambiguate
// the two, including when a strip is reordered.
// Numbers are stable API indices, not Evoral automation enum ordinals.
FxControl strip_param (Strip const& r, Proc const& p, uint32_t index) const {
    if (p==r->amp ()) {
        switch (index) {
            case 0: {
                auto gain=r->gain_control ();
                if (!gain || !gain->alist () || !r->amp ()->output_streams ().n_audio () ||
                    gain->touching () || gain->alist ()->frozen () || gain->alist ()->in_write_pass ()) return nullptr;
                auto track=std::dynamic_pointer_cast<Track> (r);
                if (track && track->freeze_state ()==Track::Frozen) return nullptr;
                auto audio=std::dynamic_pointer_cast<AudioTrack> (r);
                if (audio && !Dubbing::GainBatch::editable_fader (audio)) return nullptr;
                return gain;
            }
            case 1: return r->n_inputs ().n_audio () && r->trim () && r->trim ()->active () ? r->trim_control () : nullptr;
            case 2: return r->mute_control ();
            case 3: return r->pan_azimuth_control ();
            case 4: return r->pan_width_control ();
        }
    }
    if (index==0 && editable_send (p)) return editable_send (p)->gain_control ();
    return nullptr;
}

Json mix_lanes (Strip const& r, Proc const& p) const {
    Json items=Json::array ();
    if (p!=r->amp () && !editable_send (p)) return items;
    static char const* labels[]={"Посыл","Trim","Молча","Панорама","Ширина"};
    for (uint32_t i=0;i<5;++i) {
        auto c=strip_param (r,p,i);
        if (!c || !fx_editable (nullptr,c)) continue;
        auto raw=c->get_value (), unit=c->internal_to_interface (raw);
        if (!std::isfinite (raw) || !std::isfinite (unit)) continue;
        items.push_back ({{"index",i},{"label",i==0 && p==r->amp () ? "Фейдер" : labels[i]}, {"unit",unit},{"value",raw},
            {"writable",writable (c)}, {"min",c->lower ()},{"max",c->upper ()},{"normal",c->normal ()},
            {"toggle",i==2},{"integer",false},{"display",c->get_user_string ()},{"automation",fx_lane (nullptr,c)}});
    }
    return items;
}

// AUTO-05. Same ordered insert and native guard intervals as
// gtk2_ardour/mergeable_line.cc (Paul Davis, 2023). Work on a private
// copy until the entire stroke, including native tick rounding, is valid.
using PointMap = std::map<Temporal::timepos_t,double>;
void draw_curve (Json const& a, FxEvents const& original, PointMap& points, samplepos_t end,
                 std::function<double (double)> const& convert, size_t limit) {
    using Temporal::timepos_t;
    require (a.contains ("times") && a.contains ("values") && a["times"].is_array () && a["values"].is_array (), "curve_data");
    auto const& times=a["times"];
    auto const& values=a["values"];
    require (times.size ()>=2 && times.size ()<=1024 && times.size ()==values.size (), "curve_size");
    FxEvents::OrderedPoints stroke;
    samplepos_t last=-1;
    auto domain=original.time_domain ();
    for (size_t i=0;i<times.size ();++i) {
        require (times[i].is_number_unsigned () && times[i]<=end && values[i].is_number (),"curve_data");
        auto at=times[i].get<samplepos_t> ();
        require (at>last,"curve_crossed");
        last=at;
        timepos_t t (at);
        t.set_time_domain (domain);
        auto val=convert (values[i].get<double> ());
        require (t.samples ()>=0 && t.samples ()<=end && std::isfinite (val),"curve_time");
        // Adjacent mouse positions can resolve to the same MIDI tick.
        if (!stroke.empty () && stroke.back ().when==t) stroke.back ().value=val;
        else stroke.emplace_back (t,val);
    }
    require (stroke.size ()>=2,"curve_resolution");
    auto start=stroke.front ().when, finish=stroke.back ().when;
    // Do not hand editor_add_ordered an erased ControlEvent pointer.
    // Seed only untouched knots, then let Evoral interpolate both guards.
    FxEvents local (original.parameter (),original.descriptor (),original);
    for (auto const& p : points)
        if (p.first<start || p.first>finish) local.fast_simple_add (p.first,p.second);
    if (local.empty () && start>timepos_t (domain)) local.fast_simple_add (timepos_t (domain),stroke.front ().value);
    local.freeze ();
    require (local.editor_add_ordered (stroke,true),"curve_data");
    local.thaw ();
    PointMap prior;
    points.swap (prior);
    for (auto const* e : local.events ()) {
        if ((e->when<timepos_t (domain) || e->when.samples ()>end) && !prior.count (e->when)) continue;
        require (points.empty () || points.rbegin ()->first.samples ()<e->when.samples (),"curve_resolution");
        points.emplace_hint (points.end (),e->when,e->value);
    }
    require (points.size ()<=limit,"curve_full");
}

#include "curve_clipboard.inc.h"

// AUTO-04. Move a consecutive set of existing knots as one edit. Time is
// specified in samples even for beat-domain controls. Work on a private map
// until every new timestamp, anchor and neighbour has been checked.
void transform_points (Json const& a, std::map<Temporal::timepos_t,double>& points,
                       samplepos_t end, bool anchored, double lower, double upper, bool integral=false) {
    auto frame=[&] (char const* field) {
        require (a.contains (field) && a[field].is_number_unsigned () && a[field]<=end,"curve_time");
        return a[field].get<samplepos_t> ();
    };
    auto first=frame ("first"), last=frame ("last"), from=frame ("from"), at=frame ("at");
    require (first<=from && from<=last && a.contains ("write") && a["write"].is_boolean ()
        && a.contains ("value") && a["value"].is_number (),"curve_range");
    auto value=a["value"].get<double> ();
    bool write=a["write"].get<bool> ();
    require (!write || (std::isfinite (value) && value>=lower && value<=upper &&
        (!integral || std::round (value)==value)),"curve_value");
    std::map<Temporal::timepos_t,double> next;
    bool left=false,right=false,anchor=false;
    for (auto const& entry : points) {
        auto when=entry.first;
        auto raw=entry.second;
        auto t=when.samples ();
        if (t>=first && t<=last) {
            left|=t==first;
            right|=t==last;
            anchor|=t==from;
            if (at!=from) {
                require (!anchored || (entry.first!=points.begin ()->first && entry.first!=points.rbegin ()->first),"curve_anchor");
                auto moved=t+(at-from);
                require (moved>=0 && moved<=end,"curve_time");
                when=Temporal::timepos_t (moved);
                when.set_time_domain (entry.first.time_domain ());
                require (when.samples ()>=0 && when.samples ()<=end,"curve_time");
            }
            if (write) raw=value;
        }
        require (next.empty () || (next.rbegin ()->first<when &&
            next.rbegin ()->first.samples ()<when.samples ()),"curve_crossed");
        next.emplace_hint (next.end (),when,raw);
    }
    require (left && right && anchor,"missing_point");
    points.swap (next);
}

// REG-07 uses the same descriptor conversions, guard points and point
// ordering as mixer lanes. The origin of a region list is sample zero.
// AUTO-04. Use a single native sample or beat tick as the transition.
// Never manufacture a duplicate timestamp or sample two points from a ramp.
static void held_point (std::map<Temporal::timepos_t,double>& points,Temporal::timepos_t at,double base,double value) {
    auto zero=Temporal::timepos_t (at.time_domain ());
    if (at>zero) {
        auto before=at.decrement ();
        auto it=points.lower_bound (at);
        double previous=it==points.begin () ? base : std::prev (it)->second;
        if (it==points.begin ()) points[zero]=previous;
        require (before.samples ()<at.samples (),"curve_resolution");
        points[before]=previous;
    }
    points[at]=value;
}
void edit_fx_lane (Json const& a, Strip const& r, Proc const& p, uint64_t& revision,
                   std::shared_ptr<AudioRegion> region = {}, std::shared_ptr<RegionFxPlugin> local = {}) {
    using Temporal::timepos_t;
    require (stopped () && requested_scene < 0 && !capture, "stop_first");
    require (a.contains ("index") && a["index"].is_number_unsigned () && a["index"]<=65535);
    auto port = a["index"].get<uint32_t> ();
    auto fx = std::dynamic_pointer_cast<PluginInsert> (p);
    require ((local && region) || (fx && effect (p)) || (r && (p==r->amp () || editable_send (p))),"unknown_effect");
    auto params = local ? strip_controls (local) : fx ? strip_controls (fx) : mix_lanes (r,p);
    require (std::any_of (params.begin (),params.end (),[&](Json const& p) {
        return p["index"] == port && !p["automation"].is_null ();
    }),"protected_curve");
    Evoral::Parameter param (PluginAutomation,0,port);
    auto c = local ? insert_control (local,port) : fx ? fx->automation_control (param) : strip_param (r,p,port);
    auto env = c->alist ();
    auto end = local ? region->length_samples () : session.current_end_sample ();
    require (!local || env->time_domain ()==Temporal::AudioTime,"protected_curve");
    auto pos = [&] (char const* field) {
        require (a.contains (field) && a[field].is_number_unsigned () && a[field]<=end,"curve_time");
        timepos_t t (a[field].get<samplepos_t> ());
        t.set_time_domain (env->time_domain ());
        return t;
    };
    const bool gain = !local && !fx && port==0 && p==r->amp ();
    auto target_value = [&] {
        require (a.contains ("value") && a["value"].is_number ());
        auto unit = a["value"].get<double> ();
        require (unit>=0 && unit<=1);
        if ((!fx && !local && port==2) || (local && c->desc ().toggled)) unit=unit<.5 ? 0. : 1.;
        // A first click anchors the current fader value. A round trip
        // through float UI coordinates would change e.g. unity by one ULP.
        if (gain && env->empty () && unit==c->internal_to_interface (c->get_value ())) return double (c->get_value ());
        auto val = c->interface_to_internal (unit);
        if (local && c->desc ().integer_step) val=std::round (val);
        require (std::isfinite (val),"curve_value");
        return std::clamp<double> (val,c->lower (),c->upper ());
    };
    const auto prior = env->automation_state ();
    const double base = gain ? c->get_save_value () : c->get_value ();
    auto dest = Play;
    auto before = std::make_shared<FxEvents> (*env);
    std::map<timepos_t,double> points;
    for (auto const* e : before->events ()) points.emplace (e->when,e->value);
    const auto op = a["op"].get<std::string> ();
    if (op == "console.curve_mode") {
        auto mode = a.value ("mode","");
        require (mode=="manual" || mode=="play" || mode=="clear","invalid_mode");
        require (!points.empty (), "empty_curve");
        if (mode=="clear") {
            points.clear ();
            if (local) {
                points[timepos_t (samplepos_t (0))]=base;
                points[timepos_t (end)]=base;
            }
        }
        if (mode!="play") dest=Off;
        if (prior==dest && mode!="clear") return;
    } else if (op=="console.curve_splice") {
        auto key=(fx ? fx->plugin ()->unique_id () : std::string (gain ? "fader" : "strip"))+"/"+std::to_string (port);
        auto spec=std::find_if (params.begin (),params.end (),[&](Json const& p){return p["index"]==port;});
        if (!splice_curve (a,*before,points,end,key,base,fx_point_limit,[&] (double v,double delta) {
            require (std::abs (delta)<=1,"curve_value");
            auto unit=std::clamp<double> (c->internal_to_interface (v)+delta,0.,1.);
            if (spec->value ("toggle",false)) unit=std::round (unit);
            double raw=c->interface_to_internal (unit);
            if (spec->value ("integer",false)) raw=std::round (raw);
            return std::clamp<double> (raw,c->lower (),c->upper ());
        })) return;
    } else if (op=="console.curve_draw") {
        auto spec=std::find_if (params.begin (),params.end (),[&](Json const& p){return p["index"]==port;});
        draw_curve (a,*before,points,end,[&] (double v) {
            require (v>=0 && v<=1,"curve_value");
            if (spec->value ("toggle",false)) v=std::round (v);
            double raw=c->interface_to_internal (v);
            if (spec->value ("integer",false)) raw=std::round (raw);
            return std::clamp<double> (raw,c->lower (),c->upper ());
        },fx_point_limit);
    } else if (op=="console.curve_values") {
        auto spec=std::find_if (params.begin (),params.end (),[&](Json const& p){return p["index"]==port;});
        transform_points (a,points,end,false,c->lower (),c->upper (),spec->value ("integer",false) || spec->value ("toggle",false));
    } else if (op=="console.curve_step") {
        auto at=pos ("at");
        require (!local || at.samples ()<=end,"curve_boundary");
        held_point (points,at,base,target_value ());
    } else if (op=="console.curve_range") {
        auto left = pos ("start"), right = pos ("end");
        require (left<right && a.contains ("ramp_ms") && a["ramp_ms"].is_number_unsigned () && a["ramp_ms"]<=5000,"curve_range");
        require (left.increment ().increment ()<right,"curve_range");
        samplecnt_t samples = std::llround (a["ramp_ms"].get<double> ()*session.sample_rate ()/1000.);
        // At least one native tick on both sides. Don't collapse a ramp
        // when an audio boundary maps to the same tick in a music domain.
        timepos_t in (samplepos_t (left.samples ()+samples));
        timepos_t out (samplepos_t (std::max<samplepos_t> (0,right.samples ()-samples)));
        auto domain = env->time_domain ();
        in.set_time_domain (domain); out.set_time_domain (domain);
        auto l = left.increment (), h = right.decrement ();
        in = std::max (l,in); out = std::min (h,out);
        if (in>=out) {
            timepos_t mid (samplepos_t ((left.samples ()+right.samples ())/2));
            mid.set_time_domain (domain);
            in = mid; out = mid.increment ();
        }
        require (in>left && out>in && right>out,"curve_range");
        auto entry = points.empty () ? base : before->eval (left);
        auto exit = points.empty () ? base : before->eval (right);
        points.erase (points.lower_bound (left),points.upper_bound (right));
        points[left]=entry; points[in]=target_value (); points[out]=points[in]; points[right]=exit;
    } else {
        require (op=="console.curve_point" || op=="console.curve_remove","unknown_op");
        auto from = pos ("from");
        auto it = points.find (from);
        if (local && (from.samples ()==0 || from.samples ()==end))
            require (op=="console.curve_point" && pos ("at")==from,"curve_boundary");
        if (op=="console.curve_remove") {
            require (it!=points.end (),"missing_point");
            points.erase (it);
            if (points.empty ()) dest=Off;
        } else {
            auto at = pos ("at");
            if (it==points.end ()) {
                require (from==at,"missing_point");
                if (points.empty ()) points[timepos_t (env->time_domain ())]=base;
            } else {
                require ((it==points.begin () || std::prev (it)->first<at) &&
                    (std::next (it)==points.end () || at<std::next (it)->first),"curve_crossed");
                points.erase (it);
            }
            points[at]=target_value ();
        }
    }
    require (points.size () <= fx_point_limit,"curve_full");
    auto next = std::make_shared<FxEvents> (env->parameter (),env->descriptor (),*env);
    for (auto const& p : points) next->fast_simple_add (p.first,p.second);
    if (local) {
        auto slot=local->id ().to_s ();
        edit ({[this,region,slot,port,before,next,prior,dest,base] (double forward) {
            require (stopped () && requested_scene<0 && !capture,"stop_first");
            auto target=insert_control (region_processor (region,slot),port);
            require (fx_editable (nullptr,target),"protected_curve");
            auto mode=forward ? dest : prior;
            target->alist ()->copy_events (forward ? *next : *before);
            target->set_automation_state (mode);
            if (mode==Off) target->set_value (base,PBD::Controllable::NoGroup);
            // copy_events triggers AutomationList::StateChanged. AudioRegion
            // invalidates its cached DSP even when Play was already set.
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    auto id = p->id ().to_s ();
    auto domain = env->time_domain ();
    edit ({[this,r,id,port,param,before,next,prior,dest,base,domain] (double forward) {
        require (stopped () && requested_scene<0 && !capture,"stop_first");
        auto chain=visible_chain (r);
        auto slot=std::find_if (chain.begin (),chain.end (),[&] (Proc const& row){return row->id ().to_s ()==id;});
        require (slot!=chain.end (),"unknown_target");
        auto instance=std::dynamic_pointer_cast<PluginInsert> (*slot);
        auto control=instance ? instance->automation_control (param) : strip_param (r,*slot,port);
        require (fx_editable (instance,control) && control->alist ()->time_domain ()==domain,"protected_curve");
        auto target = forward ? dest : prior;
        control->alist ()->copy_events (forward ? *next : *before);
        if (instance) instance->set_parameter_automation_state (param,target);
        else control->set_automation_state (target);
        if (target==Off) control->set_value (base,PBD::Controllable::NoGroup);
        session.set_dirty ();
    },0,1},revision);
}
