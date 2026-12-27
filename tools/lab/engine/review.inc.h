// SPDX-License-Identifier: GPL-3.0-or-later
// Opaque per-note payloads. Rust owns the versioned schema. Keep only the
// changed record in undo history, never duplicate the whole book per edit.
// Called on the session owner, outside JACK and the display thread.
uint64_t review_version = 0;
using Notes = std::vector<std::pair<std::string,std::string>>;

static bool review_key (std::string const& id) {
    return id.size () == 32 && id.find_first_not_of ("0123456789abcdef") == std::string::npos;
}
static bool review_data (std::string const& data) {
    return !data.empty () && data.size () <= 5120 && data.size () % 4 == 0 &&
           data.find_first_not_of ("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=") == std::string::npos;
}
bool review_notes (Notes& out) const {
    auto root = session.extra_xml ("RadourReview");
    if (!root) return true;
    if (root->properties ().size () != 1 || !root->has_property_with_value ("version","1") ||
        root->children ().size () > 512) return false;
    std::set<std::string> seen;
    for (auto node : root->children ()) {
        if (node->name () != "Note" || node->properties ().size () != 1 ||
            node->children ().size () != 1 || !node->children ().front ()->is_content ()) return false;
        auto id = attr (*node,"id");
        auto const& data = node->child_content ();
        if (!review_key (id) || !review_data (data) || !seen.insert (id).second) return false;
        out.emplace_back (std::move (id),data);
    }
    return true;
}
Json review_read () const {
    Notes rows;
    if (!review_notes (rows)) return nullptr;
    return rows;
}
void review_edit (Json const& a, uint64_t& revision) {
    require (!sampling && !capture && !audition && stopped () && !armed () && requested_scene < 0 && !session.config.get_external_sync (), "stop_first");
    require (a.is_object () && a.size () == 3 && a.contains ("id") && a["id"].is_string () &&
             a.contains ("before") && a["before"].is_string () && a.contains ("after") && a["after"].is_string (), "invalid_review");
    auto id = a["id"].get<std::string> ();
    auto before = a["before"].get<std::string> ();
    auto after = a["after"].get<std::string> ();
    require (review_key (id) && (before.empty () || review_data (before)) &&
             review_data (after) && before != after, "invalid_review");
    uint64_t old_version = review_version, new_version = revision + 1;
    edit ({[this,id,before,after,old_version,new_version] (double forward) {
        Session::StateProtector protector (&session);
        require (!protector.save_in_progress () && stopped () && !capture &&
                 review_version == (forward ? old_version : new_version), "protected_review");
        auto const& previous = forward ? before : after;
        auto const& replacement = forward ? after : before;
        Notes rows;
        require (review_notes (rows), "protected_review");
        auto it = std::find_if (rows.begin (), rows.end (), [&] (auto const& r) { return r.first == id; });
        if (it == rows.end ()) {
            require (previous.empty () && !replacement.empty () && rows.size () < 512, "protected_review");
            rows.emplace_back (id,replacement);
        } else {
            require (it->second == previous, "protected_review");
            if (replacement.empty ()) rows.erase (it);
            else it->second = replacement;
        }
        auto next = std::make_unique<XMLNode> ("RadourReview");
        next->set_property ("version",1);
        for (auto const& r : rows) {
            auto* node = next->add_child ("Note");
            node->set_property ("id",r.first);
            node->add_content (r.second);
        }
        session.add_extra_xml (*next.release ());
        review_version = forward ? new_version : old_version;
        session.set_dirty ();
    },0,1},revision);
}
