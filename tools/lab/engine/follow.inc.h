// SPDX-License-Identifier: GPL-3.0-or-later
// REG-08. See libs/ardour/disk_reader.cc, playlist_ranges_moved, and
// libs/evoral/ControlList.cc, move_ranges. Surface has one undo stack for
// the playlist and the lists. Resolve by slot and parameter on each replay:
// removal followed by undo can recreate a PluginInsert at another address.
struct FollowEdit {
    std::function<FxControl ()> resolve;
    std::shared_ptr<FxEvents> before, after;
};
using FollowEdits = std::vector<FollowEdit>;
using FollowSpans = std::vector<std::pair<samplepos_t,samplepos_t>>;

static bool movable_list (FxControl const& c) {
    if (!c || !c->alist ()) return false;
    auto slave = std::dynamic_pointer_cast<SlavableAutomationControl> (c);
    auto list = c->alist ();
    return !(slave && slave->slaved ()) && !list->touching () && !list->frozen () &&
        !list->in_write_pass () && list->size ()<=32768 &&
        (list->automation_state ()==Off || list->automation_state ()==Play);
}

void prepare_follow (FollowEdits& edits, Strip const& track, FollowSpans spans, samplecnt_t delta) {
    if (!follow_regions || !delta || spans.empty ()) return;
    using Temporal::timepos_t;
    std::sort (spans.begin (), spans.end ());
    // One source edge per connected component, even with layered regions.
    std::map<timepos_t,timepos_t> ranges;
    for (auto const& span : spans) {
        timepos_t first (span.first), last (span.second);
        if (!ranges.empty () && first <= ranges.rbegin ()->second)
            ranges.rbegin ()->second = std::max (last, ranges.rbegin ()->second);
        else ranges.emplace (first, last);
    }
    // Test destination bounds directly in audio time. Subtracting a
    // duration expressed in beats is wrong across tempo changes.
    std::map<timepos_t,timepos_t> destinations;
    for (auto const& range : ranges)
        destinations.emplace (timepos_t (range.first.samples ()+delta),timepos_t (range.second.samples ()+delta));
    auto inside = [] (auto const& list, timepos_t const& t) {
        auto it = list.upper_bound (t);
        return it!=list.begin () && t<=std::prev (it)->second;
    };
    auto origin = ranges.begin ()->first;
    auto distance = origin.distance (timepos_t (origin.samples ()+delta));
    std::set<CurveList> seen;
    auto collect = [&] (FxControl const& c, std::function<FxControl ()> resolve) {
        if (!c || !c->alist () || c->alist ()->empty () || !seen.insert (c->alist ()).second) return;
        auto env = c->alist ();
        require (movable_list (c), "protected_curve");
        auto before = std::make_shared<FxEvents> (*env);
        std::map<timepos_t,double> next;
        bool changed = false;
        for (auto const* e : before->events ()) {
            auto t = e->when;
            if (inside (ranges,t)) {
                t += distance;
                changed = true;
            } else if (inside (destinations,t)) {
                // A point at the destination is replaced even if the
                // original interval carried no points for this parameter.
                changed = true;
                continue;
            }
            require (next.emplace (t,e->value).second, "curve_crossed");
        }
        if (!changed) return;
        auto after = std::make_shared<FxEvents> (env->parameter (),env->descriptor (),*env);
        for (auto const& p : next) after->fast_simple_add (p.first,p.second);
        edits.push_back ({std::move (resolve),before,after});
    };
    collect (track->gain_control (), [track] {return track->gain_control ();});
    collect (track->trim_control (), [track] {return track->trim_control ();});
    collect (track->mute_control (), [track] {return track->mute_control ();});
    auto pan = track->pannable ();
    if (pan) for (auto const& item : pan->controls ()) {
        auto key = item.first;
        collect (std::dynamic_pointer_cast<AutomationControl> (item.second),
            [track,key] () -> FxControl {
                auto p = track->pannable ();
                return p ? p->automation_control (key) : nullptr;
            });
    }
    for (auto const& proc : visible_chain (track)) {
        auto id = proc->id ();
        auto resolve = [this,track,id] () -> Proc {
            for (auto const& item : visible_chain (track)) if (item->id ()==id) return item;
            return nullptr;
        };
        if (auto send = editable_send (proc)) {
            collect (send->gain_control (), [this,resolve] () -> FxControl {
                auto p = resolve ();
                auto s = p ? editable_send (p) : nullptr;
                return s ? s->gain_control () : nullptr;
            });
        }
        if (!effect (proc)) continue;
        for (auto const& key : proc->what_can_be_automated ()) {
            collect (proc->automation_control (key), [resolve,key] () -> FxControl {
                auto p = resolve ();
                return p ? p->automation_control (key) : nullptr;
            });
        }
    }
}

static void apply_follow (FollowEdits const& edits, bool forward) {
    std::vector<CurveList> targets;
    for (auto const& e : edits) {
        auto c = e.resolve ();
        require (movable_list (c) && c->alist ()->time_domain ()==e.before->time_domain (), "protected_curve");
        targets.push_back (c->alist ());
    }
    for (size_t i=0; i<edits.size (); ++i)
        targets[i]->copy_events (forward ? *edits[i].after : *edits[i].before);
}
