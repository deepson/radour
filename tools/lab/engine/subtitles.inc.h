// SPDX-License-Identifier: GPL-3.0-or-later
// EDIT-01, VIDEO-05. Session owner only. Share validation and the native
// swap operation with gtk2_ardour/editor_dubbing.cc. The GPUI history lives
// in Surface, independently of any existing, serialized GTK history.
uint64_t cue_version = 0;
std::string cue_staging;

size_t cue_push (Json const& a) {
    require (a.is_object () && a.contains ("at") && a["at"].is_number_unsigned () &&
             a.contains ("data") && a["data"].is_string (), "invalid_cues");
    auto at = a["at"].get<uint64_t> ();
    if (!at) cue_staging.clear ();
    auto const& text = a["data"].get_ref<const std::string&> ();
    require (at == cue_staging.size () && !text.empty () && text.size () % 4 == 0 &&
             at + text.size () <= (32 * 1024 * 1024 + 2) / 3 * 4 &&
             text.find_first_not_of ("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=") == std::string::npos &&
             (!at || cue_staging.back () != '='), "invalid_cues");
    cue_staging.append (text);
    return cue_staging.size ();
}

void cue_edit (Json const& a, uint64_t& revision) {
    require (a.is_object () && !capture && !audition && requested_scene < 0 && !session.extra_xml ("DAWLabFilm"), "protected_cues");
    Session::StateProtector protector (&session);
    require (!protector.save_in_progress (), "save_in_progress");
    auto current = session.extra_xml ("DAWLabSubtitles");
    auto next = std::make_unique<XMLNode> ("DAWLabSubtitles");
    next->set_property ("version",1);
    auto string = [&a] (char const* field, size_t max) {
        require (a.contains (field) && a[field].is_string (), "invalid_cues");
        auto text = a[field].get<std::string> ();
        require (text.size () <= max && g_utf8_validate (text.data (), text.size (), nullptr) &&
                 std::none_of (text.begin (), text.end (), [] (unsigned char c) { return c < 32 || c == 127; }), "invalid_cues");
        return text;
    };
    auto kind = string ("kind",16);
    const bool settings = kind == "settings";
    const bool text_only = kind == "text";
    if (settings || text_only) {
        require (current && current->has_property_with_value ("version","1") && current->child ("Chunk"), "missing_cues");
        for (auto* p : current->properties ()) next->set_property (p->name ().c_str (),p->value ());
        for (auto* t : current->children ("Track")) next->add_child_copy (*t);
    }
    if (text_only && a.contains ("origin")) {
        // Keep the original sheet fingerprint across single-line revisions.
        // Old clients and imported documents have no such attribute.
        auto origin = string ("origin",64);
        require (origin.size () == 64 && origin.find_first_not_of ("0123456789abcdef") == std::string::npos &&
                 (!current->property ("radour-origin") || attr (*current,"radour-origin") == origin), "invalid_cues");
        next->set_property ("radour-origin",origin);
    }
    if (!settings) {
        require (text_only || kind == "import", "invalid_cues");
        std::string bytes;
        bytes.swap (cue_staging);
        if (!text_only) {
            auto source = string ("source",1024);
            require (!source.empty () && source.find ('/') == std::string::npos, "invalid_cues");
            next->set_property ("source",source);
        }
        require (!bytes.empty () && a.contains ("size") && a["size"] == bytes.size (), "invalid_cues");
        // 192 KiB of original bytes per node, identical to the GTK reader.
        constexpr size_t block = 256 * 1024;
        for (size_t i = 0; i < bytes.size (); i += block)
            next->add_child ("Chunk")->add_content (bytes.substr (i,block));
    }
    // A one-line revision retains both project and track-specific policies.
    if (!text_only) {
        auto route = string ("track",64);
        XMLNode* target = next.get ();
        if (!route.empty ()) {
            require (settings && std::any_of (tracks->begin (), tracks->end (), [&] (auto const& t){ return t->id ().to_s () == route; }), "invalid_track");
            target = nullptr;
            for (auto* t : next->children ("Track")) if (attr (*t,"id")==route) target=t;
            if (!target) {
                target=next->add_child ("Track");
                target->set_property ("id",route);
            }
        }
        auto pattern = string ("pattern",4096);
        require (a.contains ("lead") && a["lead"].is_number_unsigned () && a["lead"]<=30000 &&
                 a.contains ("offset") && a["offset"].is_number_integer () && a["offset"]>=-86400000 && a["offset"]<=86400000 &&
                 a.contains ("auto") && a["auto"].is_boolean () && a.contains ("visible") && a["visible"].is_boolean (),"invalid_cues");
        target->set_property ("pattern",pattern);
        target->set_property ("match",a["auto"].get<bool> ());
        target->set_property ("visible",a["visible"].get<bool> ());
        if (!target->property ("lane")) target->set_property ("lane",!route.empty ());
        target->set_property ("lead-ms",a["lead"].get<int> ());
        target->set_property ("offset-ms",a["offset"].get<int> ());
    }

    std::unique_ptr<SubtitleCommand> pending;
    require (SubtitleCommand::prepare (session,std::move (next),settings,pending), "protected_cues");
    if (!pending) return;
    std::shared_ptr<SubtitleCommand> cmd (std::move (pending));
    const auto before=cue_version, after=revision+1;
    edit ({[this,cmd,before,after] (double forward) {
        Session::StateProtector guard (&session);
        require (!guard.save_in_progress () && stopped () && !capture &&
                 cue_version == (forward ? before : after), "protected_cues");
        (*cmd) ();
        cue_version=forward ? after : before;
    },0,1},revision);
}
