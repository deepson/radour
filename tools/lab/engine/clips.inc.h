// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-04/06, REG-01/03/04/05, MCP-06. Included in Surface.
// Commands run on the stopped JACK session owner, never from process().
using AudioClip = std::shared_ptr<AudioRegion>;
using CurveList = std::shared_ptr<AutomationList>;
// Source ids created since the last XML snapshot. Mono filter outputs live
// under the work copy's interchange directory, with per-file channel zero.
std::map<std::string,std::string> rendered_audio;

std::string film_route () const {
    auto node = session.extra_xml ("DAWLabFilm");
    std::string text;
    if (!node) return {};
    require (node->get_property ("binding", text), "film_binding");
    auto data = Json::parse (text, nullptr, false);
    require (data.is_object (), "film_binding");
    return data.value ("track", "");
}

bool clip_locked (std::shared_ptr<AudioTrack> const& track, AudioClip const& r, std::string const& film, bool preserve_fx=false) const {
    return track->id ().to_s () == film || track->freeze_state () == Track::Frozen ||
        track->playlist ()->frozen () || r->locked () || r->position_locked () || r->video_locked () ||
        (!preserve_fx && r->has_region_fx ()) || r->time_domain () != Temporal::AudioTime;
}

// A page can contain thousands of regions with identical default fades.
// Build JSON only once per distinct curve. The key is private to one page,
// contains all scalar values (no padding) and is never persisted or hashed
// as an identity. In particular, two different sub-sample knots must not
// collapse just because they round to the same sample.
struct ClipCurveSnapshot {
    struct Point { samplepos_t sample; double value; double knot; };
    std::vector<Point> points;
    std::string key;
    char const* mode = "linear";
    double upper;
    bool knots;
    template<class T> void scalar (T v) {
        key.append (reinterpret_cast<char const*> (&v), sizeof v);
    }

    explicit ClipCurveSnapshot (CurveList const& list) {
        auto const ticks = Temporal::timepos_t (samplepos_t (1)).val ();
        PBD::RWLock::ReaderLock lock (list->lock ());
        auto const interpolation = list->interpolation ();
        switch (interpolation) {
            case Evoral::ControlList::Exponential: mode = "gain"; break;
            case Evoral::ControlList::Curved: mode = "spline"; break;
            case Evoral::ControlList::Discrete: mode = "step"; break;
            case Evoral::ControlList::Logarithmic: mode = "log"; break;
            default: break;
        }
        upper = list->descriptor ().upper;
        knots = interpolation == Evoral::ControlList::Curved && list->time_domain () == Temporal::AudioTime;
        points.reserve (list->events ().size ());
        key.reserve (16 + list->events ().size () * sizeof (Point));
        scalar (interpolation);
        scalar (upper);
        scalar (knots);
        for (auto const* e : list->events ()) {
            Point const p {e->when.samples (), e->value, knots ? e->when.val () / double (ticks) : 0.};
            points.push_back (p);
            scalar (p.sample);
            scalar (p.value);
            if (knots) scalar (p.knot);
        }
    }

    Json json () const {
        Json pts = Json::array (), positions = Json::array ();
        for (auto const& p : points) {
            pts.push_back ({p.sample, p.value});
            if (knots) positions.push_back (p.knot);
        }
        Json result = {{"points", std::move (pts)}, {"mode", mode}, {"upper", upper}};
        if (knots) result["knots"] = std::move (positions);
        return result;
    }
};

// Deduplicate the default fades and other repeated curves per page. Never
// transmit audio files, filenames or AudioRegion XML to the control client.
// The source list is the set of whole-file regions, including unused
// takes. Never expose a filesystem path or accept a path for insertion.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/source_list_base.cc#L68-L77
Json source_page (Json const& cursor) const {
    require (cursor.is_number_unsigned ());
    size_t skip=cursor.get<size_t> (), bytes=0;
    bool more=false;
    Json rows=Json::array ();
    RegionFactory::foreach_region ([&] (std::shared_ptr<Region> r) {
        if (more || !r->whole_file () || r->sources ().empty ()) return;
        if (skip) { --skip; return; }
        if (bytes>1500000 || rows.size ()>=2048) { more=true; return; }
        auto audio=std::dynamic_pointer_cast<AudioRegion> (r);
        Json sources=Json::array ();
        for (auto const& src:r->sources ()) sources.push_back (src->id ().to_s ());
        Json item={{"id",r->id ().to_s ()},{"name",r->name ()},{"tags",r->tags ()},
            {"channels",audio ? audio->n_channels () : 0},{"length",r->length_samples ()},
            {"sources",sources},{"captured_for",r->source ()->captured_for ()}};
        bytes+=item.dump ().size ();
        rows.push_back (std::move (item));
    });
    require (bytes<3900000,"source_limit");
    return {{"rows",std::move (rows)},{"more",more}};
}
Json clip_shapes (Json const& query) const {
    if (query.is_object () && query.contains ("parents")) return source_page (query["parents"]);
    bool const compact = query.is_object () && query.size () == 1 && query.contains ("rows");
    auto const& first = compact ? query["rows"] : query;
    require (first.is_number_unsigned () && first <= 16384);
    std::map<std::string,size_t> indices;
    Json curves = Json::array (), rows = Json::array (), lanes = Json::array ();
    Json rendered = Json::object ();
    size_t index = 0, bytes = 0;
    auto film = film_route ();
    auto use = [&] (CurveList const& list) {
        ClipCurveSnapshot snapshot (list);
        auto pair = indices.try_emplace (std::move (snapshot.key), curves.size ());
        if (pair.second) {
            auto c = snapshot.json ();
            bytes += c.dump ().size ();
            curves.push_back (std::move (c));
        }
        return pair.first->second;
    };
    bool more = false;
    if (first == 0) for (auto const& route : *tracks) {
        auto track = std::dynamic_pointer_cast<AudioTrack> (route);
        if (!track || !track->gain_control ()) continue;
        auto env = track->gain_control ()->alist ();
        if (!env) continue;
        bool editable = !frozen_track (track) && Dubbing::GainBatch::editable_fader (track) && env->time_domain () == Temporal::AudioTime;
        lanes.push_back ({{"track",track->id ().to_s ()},{"curve",use (env)},
                          {"enabled",env->automation_state () == Play},{"editable",editable}});
    }
    for (auto const& route : *tracks) {
        auto track = std::dynamic_pointer_cast<AudioTrack> (route);
        if (!track || !track->playlist ()) continue;
        auto list = track->playlist ()->region_list ();
        auto const route_id = track->id ().to_s ();
        auto const skip = first.get<size_t> ();
        for (auto const& region : *list) {
            auto r = std::dynamic_pointer_cast<AudioRegion> (region);
            if (!r || index++ < skip) continue;
            if (bytes > 1600000 || rows.size () >= 2048) { more = true; break; }
            Json ids = Json::array ();
            auto available = r->source_length (0).samples ();
            for (uint32_t i = 0; i < r->n_channels (); ++i) {
                auto const id = r->source (i)->id ().to_s ();
                ids.push_back (id);
                auto found = rendered_audio.find (id);
                if (found != rendered_audio.end () && !rendered.contains (id)) {
                    rendered[id] = found->second;
                    bytes += id.size () + found->second.size () + 10;
                }
                available = std::min (available, r->source_length (i).samples ());
            }
            // shape_rows = 1 accepts an array in live/clips.rs::Row order.
            // Evaluate in the legacy curve order, including for named rows.
            auto const fi = use (r->fade_in ());
            auto const fo = use (r->fade_out ());
            auto const env = use (r->envelope ());
            Json item = compact ? Json::array () : Json::object ();
            if (compact) item.get_ref<Json::array_t&> ().reserve (22);
            auto put = [&] (char const* key, Json value) {
                if (compact) item.push_back (std::move (value));
                else item[key] = std::move (value);
            };
            put ("track", route_id);
            put ("start", r->position_sample ());
            put ("id", r->id ().to_s ());
            put ("name", r->name ());
            put ("tags", r->tags ());
            put ("rgroup", r->region_group ());
            put ("effects", r->n_region_fx ());
            put ("limit", available);
            put ("sources", std::move (ids));
            put ("locked", clip_locked (track,r,film,true));
            put ("position_locked", r->position_locked ());
            put ("sync", r->sync_marked () ? Json (r->sync_position ().samples ()) : Json (nullptr));
            put ("layer", r->layer ());
            put ("opaque", r->opaque ());
            // AudioRegionView also draws the partner on layer zero. Keep
            // both optional slots even if null in the array representation.
            if (auto inverse = r->inverse_fade_in ()) put ("inverse_in", use (inverse));
            else if (compact) put ("inverse_in", nullptr);
            if (auto inverse = r->inverse_fade_out ()) put ("inverse_out", use (inverse));
            else if (compact) put ("inverse_out", nullptr);
            put ("fade_in", fi);
            put ("fade_out", fo);
            put ("env", env);
            put ("in_on", r->fade_in_active ());
            put ("out_on", r->fade_out_active ());
            put ("enabled", r->envelope_active ());
            bytes += item.dump ().size ();
            rows.push_back (std::move (item));
        }
        if (more) break;
    }
    require (bytes < 3900000,"curve_limit");
    Json page = Json::object ();
    page["lanes"] = std::move (lanes);
    page["rows"] = std::move (rows);
    page["rendered"] = std::move (rendered);
    page["curves"] = std::move (curves);
    page["more"] = more;
    page["show_fades"] = session.config.get_show_region_fades ();
    page["fades"] = session.config.get_use_region_fades ();
    return page;
}

// REG-07. Native lists created by RegionFxPlugin::set_default_automation
// end at length. Evoral::ControlList::truncate_start() instead infers the
// source length as last + 1. Preserve exact interior coordinates and use the
// native interpolation at each cut. Prepare before changing the region, on
// the stopped command thread. No per-block or callback work.
struct RegionCurves {
    using List=Evoral::ControlList;
    std::vector<std::pair<CurveList,std::shared_ptr<List>>> curves;
    void collect (std::shared_ptr<RegionFxPlugin> const& fx, samplepos_t skip, samplecnt_t length,
                  std::shared_ptr<RegionFxPlugin> const& destination={}) {
        using Temporal::timepos_t;
        for (auto const& kv : fx->controls ()) {
            auto c=std::dynamic_pointer_cast<AutomationControl> (kv.second);
            auto lane=c ? c->alist () : nullptr;
            if (!lane || lane->empty ()) continue;
            auto events=std::make_shared<List> (*lane);
            if (length>0) {
                require (lane->time_domain ()==Temporal::AudioTime,"protected_curve");
                auto dst=std::make_shared<List> (lane->parameter (),lane->descriptor (),*lane);
                auto at=[&] (samplepos_t t) {
                    if (t<=0) return events->events ().front ()->value;
                    return events->eval (timepos_t (t));
                };
                dst->fast_simple_add (timepos_t (samplepos_t (0)),at (skip));
                for (auto const* e : events->events ()) {
                    auto t=e->when.samples ()-skip;
                    if (t>0 && t<length) dst->fast_simple_add (timepos_t (t),e->value);
                }
                dst->fast_simple_add (timepos_t (length),at (skip+length));
                events=std::move (dst);
            }
            if (destination) {
                auto peer=std::dynamic_pointer_cast<AutomationControl> (destination->control (kv.first));
                require (peer && peer->alist () && peer->alist ()!=lane &&
                         peer->alist ()->automation_state ()==lane->automation_state (),"missing_plugin");
                lane=peer->alist ();
            }
            curves.emplace_back (lane,events);
        }
    }
    RegionCurves () = default;
    RegionCurves (AudioClip const& r,samplepos_t skip,samplecnt_t length) {
        for (size_t i=0;i<r->n_region_fx ();++i) collect (r->nth_plugin (i),skip,length);
    }
    void apply () const {
        for (auto const& c : curves) c.first->copy_events (*c.second);
    }
};

struct ClipMemory {
    std::shared_ptr<XMLNode> state;
    std::shared_ptr<Evoral::ControlList> envelope;
    explicit ClipMemory (AudioClip const& r)
        : state (&r->get_state ()), envelope (std::make_shared<Evoral::ControlList> (*r->envelope ())) {}
    void restore (AudioClip const& r) const {
        if (r->set_state (*state, CURRENT_SESSION_FILE_VERSION)) throw std::runtime_error ("region restore failed");
        // Region::set_state may adjust the terminal envelope point.
        r->envelope ()->copy_events (*envelope);
    }
};

// Adapted from Playlist::_split_region (GPL-2.0-or-later).
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/playlist.cc#L1503-L1558
// Copyright (C) 2005-2017 Paul Davis <paul@linuxaudiosystems.com>
// Copyright (C) 2006-2016 David Robillard <d@drobilla.net>
// Copyright (C) 2006 Sampo Savolainen <v2@iki.fi>
// Copyright (C) 2007-2012 Carl Hetherington <carl@carlh.net>
// Copyright (C) 2014-2018 Ben Loftis <ben@harrisonconsoles.com>
// Copyright (C) 2014-2018 Colin Fletcher <colin.m.fletcher@googlemail.com>
// Copyright (C) 2014-2019 Robin Gareus <robin@gareus.org>
// Copyright (C) 2015-2017 Nick Mainsbridge <mainsbridge@gmail.com>
// Copyright (C) 2015 André Nusser <andre.nusser@googlemail.com>
// Copyright (C) 2016-2017 Tim Mayberry <mojofunk@gmail.com>
// The audio clipboard belongs to this session owner. Templates are not
// registered with RegionFactory, never serialized and never added to a
// playlist. Paste creates independent regions referring to the same PCM.
struct AudioPiece {
    AudioClip region;
    samplepos_t delay;
    uint64_t layer;
    samplepos_t iteration = 0;
};
// The same region group may occur several times in an Alt+D operation.
// Allocate once per (iteration, original group), never link the copies back
// to their sources. 0 and 1 are the two distinct ungrouped states.
struct CopiedGroups {
    std::map<std::pair<samplepos_t,uint64_t>,uint64_t> assigned;
    void assign (AudioClip const& r, samplepos_t iteration = 0) {
        auto group=r->region_group ();
        if (group<=1) return;
        auto& next=assigned[{iteration,group}];
        if (!next) {
            Region::RegionGroupRetainer retain;
            next=Region::get_retained_group_id ();
        }
        r->set_region_group (next,r->is_explicitly_grouped ());
    }
};

std::vector<std::vector<AudioPiece>> audio_buffer;
samplecnt_t clipboard_span=0;

// AudioRegion::copy_plugin_state clones LV2 state with ForceIDRegeneration.
// Its XML includes the whole line even for a subsection. Re-window it from
// the parent, retaining the native control domain and interpolation.
// https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/libs/ardour/audioregion.cc#L282-L303
static void copy_region_lines (AudioClip const& src, AudioClip const& dst, samplepos_t skip, samplecnt_t length) {
    auto n=src->n_region_fx ();
    if (!n) return;
    require (n==dst->n_region_fx () && src!=dst,"missing_plugin");
    RegionCurves lines;
    for (size_t i=0;i<n;++i) {
        auto old=src->nth_plugin (i), fresh=dst->nth_plugin (i);
        require (old && fresh && old->id ()!=fresh->id () && fresh->plugin () && old->plugin () &&
                 fresh->plugin ()->unique_id ()==old->plugin ()->unique_id (),"missing_plugin");
        // Whole copies keep even nonstandard endpoints verbatim.
        lines.collect (old,skip,skip || length!=src->length_samples () ? length : 0,fresh);
    }
    lines.apply ();
    if (dst->fade_before_fx ()!=src->fade_before_fx ())
        dst->set_fade_before_fx (src->fade_before_fx ());
}

AudioClip clone_audio (AudioClip const& r, bool announce) {
    auto c = std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (r,announce,false,nullptr));
    if (!c) throw std::runtime_error ("region copy failed");
    // A subsection constructor can synthesize one terminal point.
    Evoral::ControlList events (*r->envelope ());
    c->envelope ()->copy_events (events);
    copy_region_lines (r,c,0,r->length_samples ());
    c->set_region_group (r->region_group ());
    return c;
}

AudioClip section (AudioClip const& r, samplepos_t lo, samplepos_t hi, bool announce) {
    using Temporal::timecnt_t;
    auto a = r->position_sample (), b = a + r->length_samples ();
    if (lo == a && hi == b) return clone_audio (r,announce);
    std::string name;
    RegionFactory::region_name (name, r->name (), false);
    auto props = r->derive_properties (false);
    props.add (Properties::name, name);
    props.add (Properties::length, timecnt_t (hi-lo));
    if (lo > a) props.add (Properties::right_of_split, true);
    if (hi < b) props.add (Properties::left_of_split, true);
    auto p = std::dynamic_pointer_cast<AudioRegion> (
        RegionFactory::create (r, timecnt_t (lo-a), props, announce, nullptr));
    if (!p) throw std::runtime_error ("cannot split interval");
    copy_region_lines (r,p,lo-a,hi-lo);
    return p;
}

// EDIT-03/06/08. One stop-checked transaction across all selected playlists.
// Resolve input once, reject duplicate tracks, aliases and stale IDs. A
// cross-track selection is a set of lanes times a set of half-open spans.
using Lanes = std::vector<std::shared_ptr<AudioTrack>>;
using LaneIds = std::vector<std::string>;
using Interval = std::pair<samplepos_t,samplepos_t>;
using Intervals = std::vector<Interval>;

Lanes audio_lanes (LaneIds const& ids, size_t& count) const {
    require (!ids.empty () && ids.size () <= 256, "invalid_track");
    std::map<std::string,std::shared_ptr<AudioTrack>> by_id;
    std::map<std::shared_ptr<Playlist>,size_t> owners;
    for (auto const& route : *tracks) {
        auto t = std::dynamic_pointer_cast<AudioTrack> (route);
        if (!t || !t->playlist ()) continue;
        count += t->playlist ()->region_list ()->size ();
        ++owners[t->playlist ()];
        by_id.emplace (t->id ().to_s (),t);
    }
    Lanes lanes;
    for (auto const& id : ids) {
        auto found = by_id.find (id);
        require (found != by_id.end (), "invalid_track");
        require (owners[found->second->playlist ()] == 1, "shared_playlist");
        lanes.push_back (found->second);
        by_id.erase (found);
    }
    return lanes;
}

LaneIds lane_ids (Json const& a, char const* field = "tracks") const {
    require (a.contains (field) && a[field].is_array () && !a[field].empty () &&
             a[field].size () <= 256, "invalid_track");
    LaneIds ids;
    for (auto const& id : a[field]) {
        require (id.is_string (), "invalid_track");
        ids.push_back (id.get<std::string> ());
    }
    return ids;
}

Intervals selection_spans (Json const& a) const {
    require (a.contains ("ranges") && a["ranges"].is_array () && !a["ranges"].empty () &&
             a["ranges"].size () <= 128, "clip_bounds");
    Intervals spans;
    for (auto const& pair : a["ranges"]) {
        require (pair.is_array () && pair.size () == 2 && pair[0].is_number_unsigned () &&
                 pair[1].is_number_unsigned () && pair[0] < pair[1] &&
                 pair[1].get<uint64_t> () <= (1ULL<<48), "clip_bounds");
        spans.emplace_back (pair[0].get<samplepos_t> (), pair[1].get<samplepos_t> ());
    }
    return spans;
}

// On removal libardour compacts the ordering indices. Restore the original
// rank before thawing: layer numbers alone lose ordering between overlapping
// takes when the formerly covered take becomes audible again.
template<class R, class Position>
void restore_clip (std::shared_ptr<Playlist> const& pl, std::shared_ptr<R> const& r,
                   Position start, uint64_t rank) {
    auto existing = pl->region_list ();
    std::vector<std::pair<std::shared_ptr<Region>,uint64_t>> ranks;
    for (auto const& c : *existing) ranks.emplace_back (c,c->layering_index ());
    pl->freeze ();
    pl->add_region (r,Temporal::timepos_t (start));
    for (auto const& item : ranks)
        item.first->set_layering_index (item.second + (item.second >= rank));
    r->set_layering_index (rank);
    pl->thaw ();
}

void paste_buffer (LaneIds ids, samplepos_t at, uint64_t& revision, bool ripple=false, bool all_audio=false) {
    paste_parts (ids,at,revision,ripple,all_audio,audio_buffer,clipboard_span);
}

void paste_parts (LaneIds ids, samplepos_t at, uint64_t& revision, bool ripple, bool all_audio,
                  std::vector<std::vector<AudioPiece>> const& buffer, samplecnt_t span) {
    require (!buffer.empty (), "empty_clipboard");
    require (ids.size () >= buffer.size (), "destination_count");
    ids.resize (buffer.size ());
    size_t count = 0;
    auto lanes = audio_lanes (ids,count);
    auto film = film_route ();
    for (size_t i = 0; i < lanes.size (); ++i) {
        count += buffer[i].size ();
        require (count <= 16384, "region_limit");
        for (auto const& piece : buffer[i]) {
            require (!clip_locked (lanes[i],piece.region,film,true) &&
                     lanes[i]->playlist ()->time_domain () == piece.region->time_domain (), "locked_region");
            require (at + piece.delay + piece.region->length_samples () <= session.current_end_sample (), "clip_bounds");
        }
    }
    // Like RouteTimeAxisView::paste, ripple starts at the insertion point
    // and leaves earlier overlapping regions whole. Keep clipboard silence.
    // https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/route_time_axis.cc#L1457-L1489
    struct Move { std::shared_ptr<AudioRegion> region; samplepos_t from; };
    std::vector<Move> moves;
    if (ripple) {
        for (auto const& lane : buffer)
            for (auto const& item : lane) span=std::max (span,item.delay+item.region->length_samples ());
        require (span>0 && at+span<=session.current_end_sample (),"clip_bounds");
        if (all_audio) {
            for (auto const& route : *tracks) {
                auto t=std::dynamic_pointer_cast<AudioTrack> (route);
                if (t && t->playlist () && std::find (lanes.begin (),lanes.end (),t)==lanes.end ())
                    ids.push_back (t->id ().to_s ());
            }
            size_t total=0;
            lanes=audio_lanes (ids,total);
        }
        for (auto const& lane : lanes) {
            auto list=lane->playlist ()->region_list ();
            for (auto const& r : *list) {
                if (r->position_sample ()<at) continue;
                auto part=std::dynamic_pointer_cast<AudioRegion> (r);
                require (part && !clip_locked (lane,part,film,true),"locked_region");
                require (part->position_sample ()+part->length_samples ()+span<=session.current_end_sample (),"clip_bounds");
                moves.push_back ({part,part->position_sample ()});
            }
        }
    }
    auto parts = buffer;
    CopiedGroups groups;
    for (auto& lane : parts) for (auto& piece : lane) {
        piece.region = clone_audio (piece.region,true);
        groups.assign (piece.region,piece.iteration);
    }
    std::vector<std::shared_ptr<Playlist>> playlists;
    for (auto const& t : lanes) playlists.push_back (t->playlist ());
    edit ({[this,playlists,at,span,moves=std::move (moves),parts=std::move (parts)] (double forward) {
        for (auto const& pl : playlists) pl->freeze ();
        for (auto const& m : moves) m.region->set_position (Temporal::timepos_t (m.from+(forward ? span : 0)));
        for (size_t i = 0; i < parts.size (); ++i) {
            for (auto const& piece : parts[i]) {
                if (forward) playlists[i]->add_region (piece.region,Temporal::timepos_t (at + piece.delay));
                else playlists[i]->remove_region (piece.region);
            }
        }
        for (auto const& pl : playlists) pl->thaw ();
        session.set_dirty ();
    },0,1},revision);
}

// Intersect the original regions with the union of ranges, then derive
// every output once. Repeated interval edits would cut the new fades again,
// invalidate IDs and allow partial cuts on a later rejected track.
struct AudioPart {
    AudioClip region;
    samplepos_t at;
    uint64_t index;
};
struct AudioSlice {
    AudioPart part;
    samplepos_t lo, hi;
    bool inside;
};
struct AudioPlan {
    std::shared_ptr<Playlist> pl;
    std::vector<AudioPart> keep, before, after;
    std::vector<std::pair<AudioPart,samplepos_t>> moved;
    std::vector<AudioClip> toggle;
    std::vector<AudioSlice> slices;
};
void apply_audio_plans (std::vector<AudioPlan> plans, bool mute, uint64_t& revision) {
    edit ({[this,plans=std::move (plans),mute] (double forward) {
        for (auto const& plan : plans) plan.pl->freeze ();
        for (auto const& plan : plans) {
            auto const& remove = forward ? plan.before : plan.after;
            auto const& add = forward ? plan.after : plan.before;
            for (auto const& p : remove) plan.pl->remove_region (p.region);
            for (auto const& move : plan.moved)
                move.first.region->set_position (Temporal::timepos_t (forward ? move.second : move.first.at));
            for (auto const& p : add) plan.pl->add_region (p.region,Temporal::timepos_t (p.at));
            for (auto const& p : plan.keep) p.region->set_layering_index (p.index);
            for (auto const& p : add) p.region->set_layering_index (p.index);
            for (auto const& r : plan.toggle) r->set_muted (forward ? mute : !mute);
        }
        for (auto const& plan : plans) plan.pl->thaw ();
        session.set_dirty ();
    },0,1},revision);
}

#include "bounce.inc.h"

void edit_ranges (LaneIds const& ids, Intervals spans, std::string mode, uint64_t& revision,
                  Bounce const* bounce=nullptr) {
    require (!spans.empty (), "clip_bounds");
    std::sort (spans.begin (), spans.end ());
    Intervals merged;
    for (auto const& span : spans) {
        require (span.first >= 0 && span.first < span.second && span.second <= session.current_end_sample (), "clip_bounds");
        if (!merged.empty () && merged.back ().second >= span.first)
            merged.back ().second = std::max (merged.back ().second,span.second);
        else merged.push_back (span);
    }
    // EDIT-05. Collapse the union of half-open intervals once per lane.
    // Compute from original sample positions, including unoccupied time.
    // An insertion splits material spanning the cursor. The selected span
    // supplies its duration, not a second split at the end of the gap.
    bool const insert = mode=="insert_time";
    bool const ripple = mode=="ripple_cut" || mode=="ripple_delete" || insert;
    if (insert) require (spans.size ()==1,"clip_bounds");
    auto shifted = [&] (samplepos_t at) {
        samplepos_t out=at;
        for (auto const& span : merged) {
            if (at<span.first) break;
            if (insert) out+=span.second-span.first;
            else if (ripple) out-=std::min (span.second,at)-span.first;
        }
        return out;
    };
    if (mode=="ripple_cut") mode="cut";
    if (mode=="ripple_delete") mode="delete";
    if (insert) mode="split";
    bool const save = mode == "copy" || mode == "cut";
    if (mode == "cut") mode = "delete";
    bool const mute = mode == "mute", set_mute = mute || mode == "unmute";
    require (mode == "split" || mode == "delete" || mode == "copy" || set_mute, "invalid_mode");
    size_t count = 0, copies = 0, generated = 0, removed = 0;
    auto lanes = audio_lanes (ids,count);
    std::vector<AudioPlan> plans (lanes.size ());
    if (bounce && !bounce->replace)
        return render_ranges (lanes,plans,merged.front (),*bounce,revision);
    auto film = film_route ();
    bool changed = false;
    for (size_t i = 0; i < lanes.size (); ++i) {
        auto& plan = plans[i];
        auto const& track = lanes[i];
        plan.pl = track->playlist ();
        auto rows = plan.pl->region_list ();
        for (auto const& region : *rows) {
            auto r = std::dynamic_pointer_cast<AudioRegion> (region);
            require (bool (r), "invalid_region");
            auto a = r->position_sample (), b = a + r->length_samples ();
            AudioPart part {r,a,r->layering_index ()};
            auto it = std::lower_bound (merged.begin (),merged.end (),a,
                [] (Interval const& span, samplepos_t pos) { return span.second <= pos; });
            bool const full = it != merged.end () && it->first <= a && it->second >= b;
            if (insert && b>merged.front ().first)
                require (shifted (b)<=session.current_end_sample (),"clip_bounds");
            if (it == merged.end () || it->first >= b || (mode == "split" && full) ||
                (insert && a>=merged.front ().first) || (set_mute && r->muted () == mute)) {
                if (ripple && shifted (a)!=a) {
                    require (!clip_locked (track,r,film,true) && !r->whole_file (), "locked_region");
                    plan.moved.emplace_back (part,shifted (a));
                    changed=true;
                }
                plan.keep.push_back (part);
                continue;
            }
            require (!clip_locked (track,r,film,!bounce) && !r->whole_file (), "locked_region");
            if (set_mute && full) {
                plan.toggle.push_back (r);
                plan.keep.push_back (part);
                changed = true;
                continue;
            }
            auto prepare = [&] (samplepos_t lo, samplepos_t hi, bool inside) {
                if (lo >= hi) return;
                bool copying = save && inside;
                bool emitting = mode != "copy" && (!inside || mode != "delete");
                if (!copying && !emitting) return;
                require (hi-lo >= 64, "clip_bounds");
                copies += copying;
                generated += emitting;
                require (copies <= 16384 && generated <= 16384, "region_limit");
                plan.slices.push_back ({part,lo,hi,inside});
            };
            samplepos_t pos = a;
            if (insert) {
                pos=merged.front ().first;
                prepare (a,pos,false);
                it=merged.end ();
            }
            for (; it != merged.end () && it->first < b; ++it) {
                auto lo = std::max (a,it->first), hi = std::min (b,it->second);
                prepare (pos,lo,false);
                prepare (lo,hi,true);
                pos = hi;
            }
            prepare (pos,b,false);
            if (mode != "copy") {
                plan.before.push_back (part);
                ++removed;
                changed = true;
            }
        }
    }
    require (!save || copies || ripple, "empty_interval");
    require (count - removed + generated + (bounce ? lanes.size () : 0) <= 16384, "region_limit");
    if (bounce) {
        render_ranges (lanes,plans,merged.front (),*bounce,revision);
        changed=true;
    }
    std::vector<std::vector<AudioPiece>> saved (lanes.size ());
    for (size_t i = 0; i < lanes.size (); ++i) {
        auto& plan = plans[i];
        for (auto const& slice : plan.slices) {
            auto const& p = slice.part;
            if (slice.inside && save) {
                saved[i].push_back ({section (p.region,slice.lo,slice.hi,false),
                                     slice.lo-merged.front ().first,p.index});
            } else {
                auto r = section (p.region,slice.lo,slice.hi,true);
                if (slice.inside && set_mute) r->set_muted (mute);
                plan.after.push_back ({r,ripple ? shifted (slice.lo) : slice.lo,p.index});
            }
        }
        std::vector<AudioSlice> ().swap (plan.slices);
        std::stable_sort (saved[i].begin (),saved[i].end (),[] (AudioPiece const& a, AudioPiece const& b) {
            return a.layer < b.layer;
        });
    }
    if (changed) apply_audio_plans (std::move (plans),mute,revision);
    if (save && copies) {
        audio_buffer.swap (saved);
        clipboard_span=merged.back ().second-merged.front ().first;
    }
}

#include "normalize.inc.h"
#include "follow.inc.h"

// Work on explicit region IDs, never the material between them or an
// unselected layer. Validate the entire move before creating the first
// registered copy. Do all removals before any additions (A->B, B->C).
void edit_objects (Json const& a, std::string mode, samplepos_t at, double db, uint64_t& revision, NormalTarget const* target = nullptr) {
    using PL = std::shared_ptr<Playlist>;
    struct Part {
        AudioClip region;
        PL from, to;
        samplepos_t pos;
        size_t lane;
        uint64_t rank;
        double gain;
        bool muted, opaque;
    };
    bool save = mode == "copy" || mode == "cut";
    bool add = mode == "move" || mode == "clone";
    bool remove = mode == "move" || mode == "cut" || mode == "delete";
    bool level = mode == "gain", mute = mode == "mute";
    bool polarity = mode == "invert", opacity = mode == "toggle_opaque";
    require (mode=="trim_edges" || mode=="unity" || mode=="toggle_envelope" || mode=="reset_envelope" ||
             mode=="group" || mode=="ungroup" || target || polarity || opacity || save || add || remove || level || mute || mode == "unmute", "invalid_mode");
    size_t count = 0;
    auto lanes = audio_lanes (lane_ids (a),count);
    Lanes dest;
    if (add) {
        size_t ignored = 0;
        dest = audio_lanes (lane_ids (a,"targets"),ignored);
        require (lanes.size () == dest.size (), "destination_count");
    }
    auto ids = lane_ids (a,"regions");
    std::set<std::string> wanted (ids.begin (),ids.end ());
    require (ids.size () == wanted.size (), "unknown_region");
    require (mode != "clone" || count + ids.size () <= 16384, "region_limit");
    auto film = film_route ();
    std::vector<Part> parts;
    std::map<PL,std::vector<std::pair<std::shared_ptr<Region>,uint64_t>>> ranks;
    auto first = session.current_end_sample ();
    bool changed = false;
    auto factor = std::pow (10., db / 20.);
    for (size_t i = 0; i < lanes.size (); ++i) {
        auto pl = lanes[i]->playlist ();
        auto to = add ? dest[i]->playlist () : pl;
        auto list = pl->region_list ();
        auto before = parts.size ();
        for (auto const& c : *list) {
            if (!wanted.erase (c->id ().to_s ())) continue;
            auto r = std::dynamic_pointer_cast<AudioRegion> (c);
            require (r && !r->whole_file () && !clip_locked (lanes[i],r,film,!target), "locked_region");
            if (add) require (to->time_domain () == pl->time_domain () && !clip_locked (dest[i],r,film,true), "invalid_track");
            auto pos = r->position_sample ();
            double gain = r->scale_amplitude ();
            if (level) require (std::abs (gain*factor) <= 16., "clip_value");
            changed |= level ? gain != 0 && db != 0 : r->muted () != mute;
            first = std::min (first,pos);
            parts.push_back ({r,pl,to,pos,i,r->layering_index (),gain,r->muted (),r->opaque ()});
        }
        require (before != parts.size (), "empty_lane");
    }
    require (wanted.empty (), "unknown_region");
    if (target) {
        std::vector<AudioClip> regions;
        for (auto const& p : parts) regions.push_back (p.region);
        normalize_clips (regions,*target,revision);
        return;
    }
    if (mode=="trim_edges") {
        // Editor::trim_region and Editor::trim_to_region use different end
        // conventions. Ctrl+K decrements the next start by one domain unit.
        // https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_ops.cc#L3879-L3934
        auto edge=a.value ("edge","");
        bool front=edge=="front" || edge=="previous";
        require (front || edge=="back" || edge=="next","invalid_edge");
        struct Trim {
            AudioClip region;
            Temporal::timepos_t point;
            std::shared_ptr<ClipMemory> before;
        };
        std::vector<Trim> pending;
        std::set<PL> playlists;
        for (auto const& p : parts) {
            auto r=p.region;
            auto stop=p.pos+r->length_samples ();
            Temporal::timepos_t point (at);
            if (edge=="previous" || edge=="next") {
                auto peer=p.from->find_next_region (r->position (),ARDOUR::Start,front ? 0 : 1);
                if (!peer || peer==r) continue;
                point=front ? peer->end_position () : peer->position ().decrement ();
            }
            auto where=point.samples ();
            if (where==(front ? p.pos : stop)) continue;
            auto n=front ? stop-where : where-p.pos;
            require (n>=64 && where>=0 && where<=session.current_end_sample (),"clip_bounds");
            auto offset=r->start_sample ()+(front ? where-p.pos : 0);
            require (offset>=0,"source_bounds");
            for (uint32_t c=0;c<r->n_channels ();++c)
                require (offset+n<=r->source_length (c).samples (),"source_bounds");
            pending.push_back ({r,point,std::make_shared<ClipMemory> (r)});
            playlists.insert (p.from);
        }
        if (pending.empty ()) return;
        edit ({[this,front,pending=std::move (pending),playlists=std::move (playlists)] (double forward) {
            for (auto const& p : playlists) p->freeze ();
            for (auto const& t : pending) {
                if (!forward) t.before->restore (t.region);
                else {
                    auto skip=front ? t.point.samples ()-t.region->position_sample () : 0;
                    auto len=front ? t.region->length_samples ()-skip : t.point.samples ()-t.region->position_sample ();
                    RegionCurves curves (t.region,skip,len);
                    if (front) t.region->trim_front (t.point);
                    else t.region->trim_end (t.point);
                    curves.apply ();
                }
            }
            for (auto const& p : playlists) p->thaw ();
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (mode=="unity" || mode=="reset_envelope" || mode=="toggle_envelope") {
        // Match Editor::reset_region_gain, reset_region_gain_envelopes and
        // toggle_gain_envelope_active. Resetting the points leaves active
        // flags alone, even for a selection with mixed bypass states.
        struct CurveState {
            AudioClip region;
            float gain;
            bool active;
            std::shared_ptr<Evoral::ControlList> events;
        };
        std::vector<CurveState> original;
        bool unity=mode=="unity", reset=mode=="reset_envelope";
        for (auto const& p : parts) {
            auto r=p.region;
            if (unity && r->scale_amplitude ()==1) continue;
            auto env=r->envelope ();
            if (!unity) require (env->time_domain ()==Temporal::AudioTime && !env->touching () &&
                !env->frozen () && !env->in_write_pass () && env->size ()<32768,"protected_curve");
            original.push_back ({r,r->scale_amplitude (),r->envelope_active (),
                reset ? std::make_shared<Evoral::ControlList> (*env) : nullptr});
        }
        if (original.empty ()) return;
        edit ({[this,unity,reset,original=std::move (original)] (double forward) {
            for (auto const& p : original) {
                if (unity) p.region->set_scale_amplitude (forward ? 1.f : p.gain);
                else if (!reset) p.region->set_envelope_active (forward ? !p.active : p.active);
                else if (forward) p.region->set_default_envelope ();
                else p.region->envelope ()->copy_events (*p.events);
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (mode=="group" || mode=="ungroup") {
        // Follow Editor::group_selected_regions / ungroup_selected_regions.
        // Retain full IDs including the explicit opt-out flag across undo.
        // https://github.com/Ardour/ardour/blob/22ed8656c2533e325322ff11831448e5123e0d4b/gtk2_ardour/editor_ops.cc#L2875-L2910
        std::vector<std::pair<AudioClip,uint64_t>> original;
        for (auto const& p : parts) original.emplace_back (p.region,p.region->region_group ());
        uint64_t group=0;
        if (mode=="group") {
            require (original.size ()>=2,"need_two_regions");
            Region::RegionGroupRetainer retain;
            group=Region::get_retained_group_id ();
            require (group!=0,"invalid_group");
        } else if (std::all_of (original.begin (),original.end (),[] (auto const& p) {
            return p.first->is_explicitly_ungrouped ();
        })) return;
        edit ({[this,group,original=std::move (original)] (double forward) {
            for (auto const& [r,old] : original) {
                if (!forward) r->set_region_group (old);
                else if (group) r->set_region_group (group,true);
                else r->unset_region_group (true);
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (opacity || polarity) {
        edit ({[this,parts=std::move (parts),opacity] (double forward) {
            for (auto const& p : parts) {
                if (opacity) p.region->set_opaque (forward ? !p.opaque : p.opaque);
                else p.region->set_scale_amplitude (forward ? -p.gain : p.gain);
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (level || mute || mode == "unmute") {
        if (changed) edit ({[this,parts=std::move (parts),level,mute,factor] (double forward) {
            for (auto const& p : parts) {
                if (level) p.region->set_scale_amplitude (p.gain * (forward ? factor : 1.));
                else p.region->set_muted (forward ? mute : p.muted);
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    auto delta = at - first;
    if (add) {
        for (auto const& p : parts)
            require (p.pos + delta + p.region->length_samples () <= session.current_end_sample (), "clip_bounds");
        if (mode == "move" && !delta && dest == lanes) return;
    }
    std::stable_sort (parts.begin (),parts.end (),[] (Part const& x, Part const& y) {
        return x.lane == y.lane ? x.rank < y.rank : x.lane < y.lane;
    });
    std::vector<std::vector<AudioPiece>> saved (lanes.size ());
    CopiedGroups groups;
    for (auto& p : parts) {
        if (save) saved[p.lane].push_back ({clone_audio (p.region,false),p.pos-first,p.rank});
        if (add && !remove) {
            p.region = clone_audio (p.region,true);
            groups.assign (p.region);
        }
        ranks[p.from];
        ranks[p.to];
    }
    if (add || remove) {
        for (auto& pair : ranks) {
            auto list = pair.first->region_list ();
            for (auto const& r : *list) pair.second.emplace_back (r,r->layering_index ());
        }
        FollowEdits curves;
        if (follow_regions && mode=="move" && delta) {
            std::vector<FollowSpans> spans (lanes.size ());
            for (auto const& p : parts) if (p.from==p.to)
                spans[p.lane].emplace_back (p.pos,p.pos+p.region->length_samples ());
            for (size_t i=0; i<lanes.size (); ++i) prepare_follow (curves,lanes[i],std::move (spans[i]),delta);
        }
        edit ({[this,ranks=std::move (ranks),parts=std::move (parts),delta,remove,add,curves=std::move (curves)] (double forward) {
            apply_follow (curves,forward);
            for (auto const& pair : ranks) pair.first->freeze ();
            for (auto const& p : parts) {
                // An in-place move retains its playlist layering rank. A
                // remove/add would promote it above an overlapping take.
                if (add && remove && p.from == p.to) {
                    p.region->set_position (Temporal::timepos_t (p.pos + (forward ? delta : 0)));
                    continue;
                }
                if (forward && remove) p.from->remove_region (p.region);
                if (!forward && add) p.to->remove_region (p.region);
            }
            for (auto const& p : parts) {
                if (add && remove && p.from == p.to) continue;
                if (forward && add) p.to->add_region (p.region,Temporal::timepos_t (p.pos+delta));
                if (!forward && remove) p.from->add_region (p.region,Temporal::timepos_t (p.pos));
            }
            if (!forward) for (auto const& pair : ranks)
                for (auto const& r : pair.second) r.first->set_layering_index (r.second);
            for (auto const& pair : ranks) pair.first->thaw ();
            session.set_dirty ();
        },0,1},revision);
    }
    if (save) {
        audio_buffer.swap (saved);
        clipboard_span=0;
    }
}

#include "fade_ranges.inc.h"
#include "repeats.inc.h"
#include "silence.inc.h"
#include "onsets.inc.h"
#include "fft.inc.h"
#include "region_fx.inc.h"
#include "properties.inc.h"
#include "fx_wave.inc.h"
#include "timefx.inc.h"
#include "import_audio.inc.h"

void clip_edit (Json const& a, uint64_t& revision) {
    using Temporal::timepos_t;
    require (a.is_object () && a.contains ("op") && a["op"].is_string ());
    auto op = a["op"].get<std::string> ();
    require ((requested_scene < 0 && !capture && stopped ()) ||
             ((op == "clip.import_batch" || op == "clip.import_stamped") && a.contains ("midi") && a["midi"]==false && graph_editable ()), "stop_first");
    auto frame = [&] (char const* k) {
        require (a.contains (k) && a[k].is_number_unsigned () && a[k].get<uint64_t> () <= (1ULL<<48), "clip_frame");
        return a[k].get<samplepos_t> ();
    };
    auto number = [&] (char const* k, double lo, double hi) {
        require (a.contains (k) && a[k].is_number ());
        auto v = a[k].get<double> ();
        require (std::isfinite (v) && v >= lo && v <= hi, "clip_value");
        return v;
    };
    auto flag = [&] () {
        require (a.contains ("enabled") && a["enabled"].is_boolean ());
        return a["enabled"].get<bool> ();
    };
    using List = Evoral::ControlList;
    auto edit_point = [&] (CurveList const& env, samplecnt_t length, double base) {
        std::map<timepos_t,double> points;
        List local (*env);
        for (auto const* e : local.events ()) points[e->when]=e->value;
        if (points.empty () && base >= 0.) {
            points[timepos_t (samplepos_t (0))] = base;
            points[timepos_t (length)] = base;
        }
        if (op=="automation.splice" || op=="clip.splice") {
            require (!points.empty (), "empty_curve");
            auto end=base<0. ? std::min (length,points.rbegin ()->first.samples ()) : length;
            if (!splice_curve (a,local,points,end,"amplitude",base,32767,[&] (double v,double delta) {
                require (delta>=-60 && delta<=24,"curve_value");
                return std::min<double> (v*std::pow (10.,delta/20.),env->descriptor ().upper);
            })) return std::shared_ptr<List> {};
            auto result=std::make_shared<List> (env->parameter (),env->descriptor (),*env);
            for (auto const& p : points) result->fast_simple_add (p.first,p.second);
            return result;
        }
        if (op=="automation.draw" || op=="clip.draw") {
            require (!points.empty (), "empty_curve");
            draw_curve (a,local,points,base<0. ? std::min (length,points.rbegin ()->first.samples ()) : length,[&](double v) {
                require (v>=0 && v<=env->descriptor ().upper,"curve_value");
                return v;
            },32767);
            auto drawn=std::make_shared<List> (env->parameter (),env->descriptor (),*env);
            for (auto const& p : points) drawn->fast_simple_add (p.first,p.second);
            return drawn;
        }
        if (op=="clip.step" || op=="automation.step") {
            auto at=frame ("at");
            require (at<=length && !points.empty (),"clip_bounds");
            held_point (points,timepos_t (at),base<0 ? points.begin ()->second : base,number ("gain",0,env->descriptor ().upper));
            require (points.size ()<=32767,"curve_full");
            auto result=std::make_shared<List> (env->parameter (),env->descriptor (),*env);
            for (auto const& p:points) result->fast_simple_add (p.first,p.second);
            return result;
        }
        const auto prior = frame ("from");
        require (prior <= length, "clip_bounds");
        auto it = std::find_if (points.begin (),points.end (),[prior](auto const& p){return p.first.samples ()==prior;});
        if (op=="clip.points" || op=="automation.points") {
            require (!env->empty (),"empty_curve");
            transform_points (a,points,length,base<0.,0.,env->descriptor ().upper);
        } else if (op=="clip.remove_point" || op=="automation.remove_point") {
            require (it!=points.end () && (base>=0. ? points.size ()>1 : (it!=points.begin () && std::next (it)!=points.end ())), "curve_anchor");
            points.erase (it);
        } else {
            auto at = frame ("at");
            require (at <= length && (at==prior || it!=points.end ()) &&
                     (base >= 0. || at < length || (it != points.end () && at==prior)), "clip_bounds");
            double v = number ("gain",0,env->descriptor ().upper);
            if (it!=points.end ()) {
                require (at==prior || ((it==points.begin () ? base>=0. : std::prev(it)->first.samples ()<at) &&
                    (std::next(it)==points.end () ? base>=0. : at<std::next(it)->first.samples ())), "curve_anchor");
                points.erase (it);
            }
            points[timepos_t (at)]=v;
        }
        auto next = std::make_shared<List> (env->parameter (),env->descriptor (),*env);
        for (auto const& p : points) next->fast_simple_add (p.first,p.second);
        return next;
    };
    if (op=="automation.follow") {
        follow_regions = flag ();
        return;
    }
    if (op.rfind ("automation.",0)==0) {
        require (a.contains ("track") && a["track"].is_string ());
        std::shared_ptr<AudioTrack> t;
        for (auto const& tr : *tracks) if (a["track"] == tr->id ().to_s ()) t = std::dynamic_pointer_cast<AudioTrack> (tr);
        require (!frozen_track (t),"frozen_track");
        require (Dubbing::GainBatch::editable_fader (t), "protected_gain");
        auto g = t->gain_control ();
        auto env = g->alist ();
        require (env->time_domain () == Temporal::AudioTime && env->size () < 32768, "protected_curve");
        auto before = std::make_shared<List> (*env);
        std::shared_ptr<List> next;
        auto state = env->automation_state ();
        auto dest = Play;
        double base = g->get_save_value ();
        if (op == "automation.range") {
            auto left = frame ("start"), right = frame ("end");
            require (left>=0 && right<=session.current_end_sample () && right-left>=2, "clip_bounds");
            double db = number ("db",-60,24), ramp = number ("ramp_ms",0,5000);
            Dubbing::GainBatch batch ({{left,right}},session.sample_rate (),Dubbing::GainSettings {db,ramp,ramp});
            next = batch.fader_curve (t);
            require (bool (next), "protected_curve");
        } else if (op == "automation.enable") {
            dest = flag () ? Play : Off;
            if (state==dest) return;
            require (!before->empty (), "empty_curve");
            next = before;
        } else if (op == "automation.reset") {
            next = std::make_shared<List> (env->parameter (),env->descriptor (),*env);
            dest = Off;
        } else {
            require (op=="automation.step" || op=="automation.splice" || op=="automation.draw" || op=="automation.point" || op=="automation.points" || op=="automation.remove_point", "unknown_op");
            require (state==Play || before->empty (), "inactive_curve");
            next = edit_point (env,session.current_end_sample (),base);
            if (!next) return;
        }
        edit ({[this,t,g,env,before,next,state,dest,base] (double forward) {
            require (Dubbing::GainBatch::editable_fader (t) && env == g->alist (), "protected_gain");
            auto target = forward ? dest : state;
            env->copy_events (forward ? *next : *before);
            g->set_automation_state (target);
            if (target == Off) g->set_value (base,PBD::Controllable::NoGroup);
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (op=="clip.bounce") {
        require (a.contains ("processed") && a["processed"].is_boolean () &&
                 a.contains ("replace") && a["replace"].is_boolean () &&
                 a.contains ("name") && a["name"].is_string ());
        Bounce spec{a["name"].get<std::string> (),a["processed"]==true,a["replace"]==true};
        return edit_ranges (lane_ids (a),{{frame ("start"),frame ("end")}},"delete",revision,&spec);
    }
    if (op == "clip.normalize") {
        for (auto key : {"each","true_peak","use_rms","use_lufs"})
            require (a.contains (key) && a[key].is_boolean ());
        NormalTarget target {float (number ("peak",-112,0)),float (number ("rms",-112,0)),
            float (number ("lufs",-48,0)),a["each"]==true,a["true_peak"]==true,
            a["use_rms"]==true,a["use_lufs"]==true};
        edit_objects (a,"normalize",0,0,revision,&target);
        return;
    }
    if (op=="clip.reverse" || op=="clip.timefx") {
        time_effect (a,revision,op=="clip.reverse");
        return;
    }
    if (op=="clip.split_onsets") return split_onsets (a,revision);
    if (op=="clip.strip_silence") {
        strip_silence (a,revision,true);
        return;
    }
    if (op=="clip.repeat" || op=="clip.repeat_ranges")
        return repeat_audio (a,op=="clip.repeat_ranges",number ("times",1,1000000),revision);
    if (op=="clip.trim_edges") return edit_objects (a,"trim_edges",frame ("at"),0,revision);
    if (op=="clip.fade_range" || op=="clip.fades")
        return fade_batch (a,op=="clip.fade_range",op=="clip.fades" ? frame ("length") : 0,revision);
    if (op == "clip.objects" || op == "clip.relocate" || op == "clip.level") {
        if (op == "clip.relocate") {
            require (a.contains ("copy") && a["copy"].is_boolean ());
            edit_objects (a,a["copy"] == true ? "clone" : "move",frame ("at"),0,revision);
        } else if (op == "clip.level") {
            edit_objects (a,"gain",0,number ("db",-60,24),revision);
        } else {
            auto mode = a.value ("mode","");
            require (mode != "trim_edges" && mode != "gain" && mode != "move" && mode != "clone", "invalid_mode");
            edit_objects (a,mode,0,0,revision);
        }
        return;
    }
    if (op == "clip.ripple_paste") {
        require (a.contains ("all_audio") && a["all_audio"].is_boolean ());
        paste_buffer (lane_ids (a),frame ("at"),revision,true,a["all_audio"].get<bool> ());
        return;
    }
    if (op == "clip.paste_group") {
        paste_buffer (lane_ids (a),frame ("at"),revision);
        return;
    }
    if (op == "clip.time") {
        require (a.contains ("mode") && (a["mode"]=="cut" || a["mode"]=="delete" || a["mode"]=="insert"));
        edit_ranges (lane_ids (a),selection_spans (a),a["mode"]=="insert" ? "insert_time" :
            a["mode"]=="cut" ? "ripple_cut" : "ripple_delete",revision);
        return;
    }
    if (op == "clip.selection") {
        require (a.contains ("mode") && a["mode"].is_string () &&
            (a["mode"]=="delete" || a["mode"]=="copy" || a["mode"]=="cut" || a["mode"]=="mute" || a["mode"]=="unmute" || a["mode"]=="split"));
        edit_ranges (lane_ids (a),selection_spans (a),a["mode"],revision);
        return;
    }
    if (op=="clip.import_batch" || op=="clip.import_stamped") return import_audio (a,frame ("at"),revision);
    if (op=="clip.place") {
        require (a.contains ("region") && a["region"].is_string () &&
                 a.contains ("track") && a["track"].is_string ());
        // Either an active audio region or an entry in the source list,
        // never a deleted clip retained only by native undo history.
        AudioClip src;
        auto id=a["region"].get<std::string> ();
        for (auto const& route:*tracks) {
            auto t=std::dynamic_pointer_cast<AudioTrack> (route);
            if (!t || !t->playlist ()) continue;
            auto list=t->playlist ()->region_list ();
            for (auto const& c:*list) if (c->id ().to_s ()==id) {
                src=std::dynamic_pointer_cast<AudioRegion> (c);
                require (src && !clip_locked (t,src,film_route (),true),"locked_region");
            }
        }
        std::shared_ptr<Region> midi_parent;
        if (!src) RegionFactory::foreach_region ([&] (std::shared_ptr<Region> r) {
            if (!r->whole_file () || r->id ().to_s ()!=id) return;
            src=std::dynamic_pointer_cast<AudioRegion> (r);
            if (!src) midi_parent=std::dynamic_pointer_cast<MidiRegion> (r);
        });
        if (midi_parent) return midi_placements (a,frame ("at"),{midi_parent},true,revision);
        require (src && src->length_samples ()>0 && src->n_channels ()>0,"unknown_region");
        for (uint32_t i=0;i<src->n_channels ();++i)
            require (src->start_sample ()+src->length_samples ()<=src->source_length (i).samples (),"source_bounds");
        paste_parts ({a["track"].get<std::string> ()},frame ("at"),revision,false,false,
                     {{{src,0,0}}},src->length_samples ());
        return;
    }
    if (op == "clip.paste" || op == "clip.interval" || op == "clip.collect") {
        require (a.contains ("track") && a["track"].is_string ());
        LaneIds ids {a["track"].get<std::string> ()};
        if (op == "clip.paste") {
            paste_buffer (ids,frame ("at"),revision);
            return;
        }
        std::string mode;
        if (op == "clip.collect") {
            require (a.contains ("cut") && a["cut"].is_boolean ());
            mode = a["cut"].get<bool> () ? "cut" : "copy";
        } else {
            require (a.contains ("mode") && a["mode"].is_string ());
            mode = a["mode"].get<std::string> ();
            require (mode=="delete" || mode=="split" || mode=="mute" || mode=="unmute", "invalid_mode");
        }
        edit_ranges (ids,{{frame ("start"),frame ("end")}},mode,revision);
        return;
    }
    require (a.contains ("region") && a["region"].is_string ());
    AudioClip r;
    std::shared_ptr<AudioTrack> track;
    size_t count = 0;
    for (auto const& route : *tracks) {
        auto t = std::dynamic_pointer_cast<AudioTrack> (route);
        if (!t || !t->playlist ()) continue;
        auto list = t->playlist ()->region_list ();
        count += list->size ();
        for (auto const& c : *list) if (a["region"] == c->id ().to_s ()) {
            require (!r, "shared_playlist");
            r = std::dynamic_pointer_cast<AudioRegion> (c);
            track = t;
        }
    }
    require (bool (r), "unknown_region");
    auto pl = track->playlist ();
    if (op == "clip.position_lock") {
        auto on = flag ();
        if (r->position_locked () == on) return;
        require (track->id ().to_s () != film_route () && track->freeze_state () != Track::Frozen &&
                 !pl->frozen () && !r->locked () && !r->video_locked () &&
                 r->time_domain () == Temporal::AudioTime, "locked_region");
        edit ({[this,r,on] (double forward) {
            r->set_position_locked (forward ? on : !on);
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    require (!clip_locked (track,r,film_route (),true), "locked_region");
    if (op.rfind ("clip.fx_",0)==0) return edit_region_fx (a,revision,r);
    if (op=="clip.properties") return property_edit (a,revision,track,r);
    if (op == "clip.layer") {
        auto how = a.value ("direction","");
        require (how=="up" || how=="down" || how=="top" || how=="bottom", "invalid_direction");
        auto members = pl->region_list ();
        std::vector<std::pair<std::shared_ptr<Region>,uint64_t>> before;
        for (auto const& c : *members) before.emplace_back (c,c->layering_index ());
        edit ({[this,r,pl,how,before=std::move (before)] (double forward) {
            // Ardour computes actual layers from the complete playlist.
            // Perform a native layer operation under freeze so relayer()
            // is scheduled on thaw even when restoring the original ranks.
            pl->freeze ();
            if (how=="up") r->raise ();
            else if (how=="down") r->lower ();
            else if (how=="top") r->raise_to_top ();
            else r->lower_to_bottom ();
            if (!forward) for (auto const& p : before) p.first->set_layering_index (p.second);
            pl->thaw ();
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    auto length = r->length_samples (), start = r->position_sample (), end = start + length;
    auto copy_clip = [this,r] () {
        auto copy=clone_audio (r,true);
        CopiedGroups ().assign (copy);
        return copy;
    };
    if (op == "clip.stash") {
        require (a.contains ("cut") && a["cut"].is_boolean () && !r->whole_file ());
        std::vector<std::vector<AudioPiece>> saved {{{clone_audio (r,false),0,0}}};
        if (a["cut"].get<bool> ()) {
            auto layer = r->layering_index ();
            edit ({[this,pl,r,start,layer] (double forward) {
                if (forward) pl->remove_region (r);
                else restore_clip (pl,r,start,layer);
                session.set_dirty ();
            },0,1},revision);
        }
        audio_buffer.swap (saved);
        clipboard_span=length;
        return;
    }
    if (op == "clip.transfer") {
        auto at = frame ("at");
        require (a.contains ("track") && a["track"].is_string () && a.contains ("copy") && a["copy"].is_boolean ());
        bool duplicate = a["copy"];
        require (!duplicate || count < 16384, "region_limit");
        require (at + length <= session.current_end_sample (), "clip_bounds");
        std::shared_ptr<AudioTrack> target;
        for (auto const& item : *tracks)
            if (item->id ().to_s () == a["track"]) target = std::dynamic_pointer_cast<AudioTrack> (item);
        require (target && target != track && target->playlist () && !clip_locked (target,r,film_route (),true), "invalid_track");
        auto dest = target->playlist ();
        require (dest != pl && dest->time_domain () == pl->time_domain (), "invalid_playlist");
        for (auto const& item : *tracks)
            if (auto t = std::dynamic_pointer_cast<AudioTrack> (item))
                require (t == target || t->playlist () != dest, "shared_playlist");
        // Retain the native object and ID on move. Restore the original
        // layer on undo even when another region covered this one.
        auto part = duplicate ? copy_clip () : r;
        auto layer = r->layering_index ();
        edit ({[this,pl,dest,part,start,at,duplicate,layer] (double forward) {
            if (forward) {
                if (!duplicate) pl->remove_region (part);
                dest->add_region (part,timepos_t (at));
            } else {
                dest->remove_region (part);
                if (!duplicate) restore_clip (pl,part,start,layer);
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    if (op == "clip.split" || op == "clip.copy" || op == "clip.delete") {
        require (count < 16384 || op == "clip.delete", "region_limit");
        auto at = op == "clip.delete" ? start : frame ("at");
        if (op == "clip.split") require (at >= start+64 && at <= end-64, "clip_bounds");
        if (op == "clip.copy") require (at+length <= session.current_end_sample (), "clip_bounds");
        // Retain the actual libardour objects for redo (same region IDs,
        // playlist, sources, envelope and inverse fades).
        edit ({[this,pl,r,op,at,start,copy_clip,rank=r->layering_index (),parts=std::vector<AudioClip>{}] (double forward) mutable {
            if (!forward) {
                for (auto const& c : parts) pl->remove_region (c);
                if (op != "clip.copy") restore_clip (pl,r,start,rank);
            } else if (op == "clip.split" && parts.empty ()) {
                std::set<std::string> old;
                auto before = pl->region_list ();
                for (auto const& c : *before) old.insert (c->id ().to_s ());
                pl->split_region (r,timepos_t (at));
                auto after = pl->region_list ();
                for (auto const& c : *after) if (!old.count (c->id ().to_s ()))
                    parts.push_back (std::dynamic_pointer_cast<AudioRegion> (c));
                try {
                    require (parts.size ()==2 && parts[0] && parts[1],"split_failed");
                    for (auto const& c : parts)
                        copy_region_lines (r,c,c->position_sample ()-start,c->length_samples ());
                } catch (...) {
                    for (auto const& c : parts) if (c) pl->remove_region (c);
                    restore_clip (pl,r,start,rank);
                    throw;
                }
            } else {
                if (op == "clip.copy" && parts.empty ()) {
                    parts.push_back (copy_clip ());
                }
                if (op != "clip.copy") pl->remove_region (r);
                for (auto const& c : parts) pl->add_region (c,op == "clip.copy" ? timepos_t (at) : c->position ());
            }
            session.set_dirty ();
        },0,1},revision);
        return;
    }
    std::function<void ()> change;
    if (op == "clip.slip") {
        auto offset = frame ("offset");
        if (offset == r->start_sample ()) return;
        for (uint32_t i=0; i<r->n_channels (); ++i)
            require (offset + length <= r->source_length (i).samples (), "source_bounds");
        change = [r,offset] { r->set_start (timepos_t (offset)); };
    } else if (op == "clip.opaque") {
        auto on = flag ();
        if (on == r->opaque ()) return;
        change = [r,on] { r->set_opaque (on); };
    } else if (op == "clip.tags") {
        require (a.contains ("tags") && a["tags"].is_string ());
        auto tags=a["tags"].get<std::string> ();
        require (tags.size ()<=256 && g_utf8_validate (tags.c_str (),tags.size (),nullptr),"invalid_name");
        for (unsigned char c:tags) require (c>=32 && c!=127,"invalid_name");
        auto before=r->tags ();
        if (before==tags) return;
        edit ({[this,r,before,tags] (double forward) {
            r->set_tags (forward ? tags : before);
            session.set_dirty ();
        },0,1},revision);
        return;
    } else if (op == "clip.rename") {
        auto name = a.value ("name","");
        require (!name.empty () && name.size () <= 256 && name.find_first_not_of (" ")!=std::string::npos &&
                 g_utf8_validate (name.c_str (),name.size (),nullptr), "invalid_name");
        for (unsigned char c : name) require (c >= 32 && c != 127, "invalid_name");
        if (name == r->name ()) return;
        change = [r,name] {r->set_name (name);};
    } else if (op == "clip.sync") {
        auto at = frame ("at");
        require (start <= at && at < end, "clip_bounds");
        if (r->sync_marked () && r->sync_position ().samples () == at) return;
        change = [r,at,start,end] {
            r->set_sync_position (timepos_t (at));
            // clear_sync_position leaves the old source offset in place.
            // Re-marking that exact sample must set sync_marked as well.
            if (!r->sync_marked () && end-start>1) {
                r->set_sync_position (timepos_t (at == start ? start+1 : start));
                r->set_sync_position (timepos_t (at));
            }
        };
    } else if (op == "clip.clear_sync") {
        if (!r->sync_marked ()) return;
        change = [r] {r->clear_sync_position ();};
    } else if (op == "clip.move") {
        auto at = frame ("at");
        require (at + length <= session.current_end_sample (), "clip_bounds");
        if (at == start) return;
        FollowEdits curves;
        prepare_follow (curves,track,{{start,end}},at-start);
        edit ({[this,r,start,at,curves=std::move (curves)] (double forward) {
            apply_follow (curves,forward);
            r->set_position (timepos_t (forward ? at : start));
            session.set_dirty ();
        },0,1},revision);
        return;
    } else if (op == "clip.trim" || op == "clip.trim_fade") {
        auto left = frame ("start"), right = frame ("end");
        require (left < right && right-left >= 64 && left < end && right > start &&
                 left + r->start_sample () >= start && right <= session.current_end_sample (), "clip_bounds");
        for (uint32_t i=0; i<r->n_channels (); ++i)
            require (right-start+r->start_sample () <= r->source_length (i).samples (), "source_bounds");
        if (left==start && right==end) return;
        // TrimDrag::preserve_fade_anchor, gtk2_ardour/editor_drag.cc.
        // Derive the new length from the same region snapshot, never from
        // a second client command after trimming. One native undo restores both.
        const bool anchor = op == "clip.trim_fade";
        const bool input = left != start;
        samplecnt_t adjusted = 0;
        if (anchor) {
            require (!input || right == end, "one_edge");
            require (session.config.get_use_region_fades (), "fades_disabled");
            adjusted = input ? r->fade_in_length ().samples () + start - left
                             : r->fade_out_length ().samples () + right - end;
            require (adjusted >= 1 && adjusted < right-left, "fade_bounds");
        }
        change = [r,left,right,anchor,input,adjusted,start] {
            RegionCurves curves (r,left-start,right-left);
            r->trim_to (timepos_t (left), Temporal::timecnt_t (right-left));
            curves.apply ();
            if (anchor && input) {
                r->set_fade_in_length (adjusted);
                r->set_fade_in_active (true);
            } else if (anchor) {
                r->set_fade_out_length (adjusted);
                r->set_fade_out_active (true);
            }
        };
    } else if (op == "clip.gain") {
        double g = number ("gain",-16,16);
        if (std::abs (r->scale_amplitude ()-g)<1e-7) return;
        change = [r,g] { r->set_scale_amplitude (g); };
    } else if (op == "clip.mute") {
        bool on = flag ();
        if (r->muted () == on) return;
        change = [r,on] { r->set_muted (on); };
    } else if (op == "clip.fade") {
        require (a.contains ("edge") && (a["edge"]=="in" || a["edge"]=="out") && a.contains ("shape"));
        bool in = a["edge"]=="in";
        auto len = frame ("length");
        auto other = in ? r->fade_out_length ().samples () : r->fade_in_length ().samples ();
        bool active = in ? r->fade_out_active () : r->fade_in_active ();
        require (!len || (len >= 64 && len <= length && (!active || len+other <= length)), "fade_bounds");
        require (!len || session.config.get_use_region_fades (), "fades_disabled");
        static const std::map<std::string,FadeShape> shapes = {{"linear",FadeLinear},{"power",FadeConstantPower},
            {"fast",FadeFast},{"slow",FadeSlow},{"symmetric",FadeSymmetric}};
        require (a["shape"].is_string ());
        auto kind = a["shape"].get<std::string> ();
        require (kind=="keep" || shapes.count (kind), "fade_shape");
        change = [r,in,len,kind] {
            if (in) {
                if (len && kind=="keep") r->set_fade_in_length (len);
                else if (len) r->set_fade_in (shapes.at (kind),len);
                r->set_fade_in_active (len>0);
            } else {
                if (len && kind=="keep") r->set_fade_out_length (len);
                else if (len) r->set_fade_out (shapes.at (kind),len);
                r->set_fade_out_active (len>0);
            }
        };
    } else if (op == "clip.envelope") {
        auto on = flag ();
        if (on == r->envelope_active ()) return;
        change = [r,on] {r->set_envelope_active (on);};
    } else if (op == "clip.reset") {
        change = [r] {r->set_default_envelope (); r->set_envelope_active (false);};
    } else {
        auto env = r->envelope ();
        require (env->time_domain ()==Temporal::AudioTime && !env->touching () && !env->frozen () &&
                 !env->in_write_pass () && env->size () < 32768, "protected_curve");
        std::shared_ptr<List> next;
        if (op=="clip.range") {
            auto left = frame ("start"), right = frame ("end");
            require (left>=start && right<=end && right-left>=2, "clip_bounds");
            double db = number ("db",-60,24), ramp = number ("ramp_ms",0,5000);
            Dubbing::GainBatch batch ({{left,right}},session.sample_rate (),Dubbing::GainSettings {db,ramp,ramp});
            next = batch.region_curve (r);
            require (bool (next), "protected_curve");
        } else {
            require (op=="clip.step" || op=="clip.splice" || op=="clip.draw" || op=="clip.point" || op=="clip.points" || op=="clip.remove_point", "unknown_op");
            next = edit_point (env,length,-1.);
            if (!next) return;
        }
        change = [r,env,next] {r->set_envelope_active (true); env->copy_events (*next);};
    }

    auto before = std::make_shared<ClipMemory> (r);
    edit ({[this,r,change,before,after=std::shared_ptr<ClipMemory>{}] (double forward) mutable {
        if (!forward) before->restore (r);
        else if (after) after->restore (r);
        else {change (); after=std::make_shared<ClipMemory> (r);}
        session.set_dirty ();
    },0,1},revision);
}
