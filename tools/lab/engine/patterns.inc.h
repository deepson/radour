// SPDX-License-Identifier: GPL-3.0-or-later
// STEP-03/04. Pattern settings live in Session/Extra. The arrangement
// itself is ordinary MIDI. Stock clients need no sequencer at playback.
static constexpr char const* pattern_node = "RadourPatterns";

static bool pattern_valid (Json const& rows) {
    if (!rows.is_array () || rows.size () > 8) return false;
    for (auto const& r : rows) {
        if (!r.is_array () || r.size () != 52) return false;
        for (auto const& v : r) if (!v.is_number_integer () || v < 0 || v > 1920) return false;
        // A row always retains all 16 cells, even when its cycle is shortened.
        if (r[0] > 127 || r[1] > 15 || r[2] < 1 || r[2] > 16) return false;
        if (r[3] != 120 && r[3] != 240 && r[3] != 480 && r[3] != 960 && r[3] != 1920) return false;
        for (size_t j = 4; j < r.size (); j += 3) {
            // Velocity zero is a rest. Gate is a percentage of one cell.
            if (r[j] > 127 || r[j+1] < 1 || r[j+1] > 100 || r[j+2] > 127) return false;
        }
    }
    return true;
}

Json pattern_rows (size_t bank) const {
    auto root = session.extra_xml (pattern_node);
    if (!root) return Json::array ();
    if (attr (*root, "version") != "1") return nullptr;
    auto const& entries = root->children (std::string (1, "ABCDEFGH"[bank]));
    if (entries.empty ()) return Json::array ();
    if (entries.size () != 1 || !entries[0]->children ().empty () || entries[0]->properties ().size () != 1) return nullptr;
    auto text = attr (*entries[0], "rows");
    if (text.empty () || text.size () > 4096 || text.find_first_not_of ("[]0123456789, ") != std::string::npos) return nullptr;
    auto data = Json::parse (text, nullptr, false);
    return pattern_valid (data) ? data : Json (nullptr);
}

Json pattern_snapshot () const {
    auto data = Json::array ();
    for (size_t i = 0; i < 8; ++i) data.push_back (pattern_rows (i));
    return data;
}

void pattern_store (Json const& a, uint64_t& revision) {
    require (stopped () && !capture && !armed () && requested_scene < 0, "stop_first");
    require (a.contains ("bank") && a["bank"].is_number_unsigned () && a["bank"] < 8 &&
             a.contains ("before") && a.contains ("after") && pattern_valid (a["before"]) &&
             pattern_valid (a["after"]), "invalid_pattern");
    auto bank = a["bank"].get<size_t> ();
    require (pattern_rows (bank) == a["before"], "pattern_conflict");
    if (a["before"] == a["after"]) return;
    edit ({[this,bank,before=a["before"],after=a["after"]](double forward) {
        require (stopped () && !capture && !armed () && requested_scene < 0, "stop_first");
        require (pattern_rows (bank) == (forward ? before : after), "pattern_conflict");
        auto root = session.extra_xml (pattern_node, true);
        root->set_property ("version", "1");
        std::string key (1, "ABCDEFGH"[bank]);
        auto const& selected = forward ? after : before;
        root->remove_nodes_and_delete (key);
        if (!selected.empty ()) root->add_child (key.c_str ())->set_property ("rows", selected.dump ());
        session.set_dirty ();
    },0,1},revision);
}

void sequence (Json const& a, std::shared_ptr<MidiRegion> const& clip, uint64_t& revision) {
    require (stopped () && !capture && !armed () && requested_scene < 0, "stop_first");
    require (a.contains ("tick") && a["tick"].is_number_unsigned () && a["tick"] <= 1000000000 &&
             a.contains ("sections") && a["sections"].is_array () && !a["sections"].empty () &&
             a["sections"].size () <= 32, "invalid_pattern");
    auto const end = clip->length ().beats ().to_ticks ();
    auto pos = a["tick"].get<int64_t> ();
    auto notes = Json::array ();
    for (auto const& section : a["sections"]) {
        require (section.is_array () && section.size () == 3 && section[0].is_number_unsigned () && section[0] < 8 &&
                 section[1].is_number_unsigned () && section[1] > 0 && section[1] <= 1000000000 &&
                 section[2].is_number_unsigned () && section[2] > 0 && section[2] <= 256, "invalid_pattern");
        auto rows = pattern_rows (section[0].get<size_t> ());
        require (rows.is_array () && !rows.empty (), "empty_pattern");
        int64_t span = section[1].get<int64_t> (), count = section[2].get<int64_t> ();
        require (pos + span * count <= end && pos + span * count <= 1000000000, "outside_clip");
        auto before = notes.size ();
        for (auto const& row : rows) {
            auto r = row.get<std::vector<int>> ();
            // Walk active cells by their own period, not by a global playhead
            // modulo the shortest row. A new section/repetition resets phase.
            for (int j = 0; j < r[2]; ++j) {
                int i = 4 + 3*j;
                if (!r[i]) continue;
                int velocity = std::min (127, r[i] + r[i+2]);
                int gate = (r[3] * r[i+1] + 50) / 100;
                for (int64_t tick = j*r[3]; tick < span; tick += r[2]*r[3]) {
                    require (tick + gate <= span, "pattern_tail");
                    require (notes.size () + count <= 1024, "pattern_limit");
                    for (int k = 0; k < count; ++k)
                        notes.push_back (Json::array ({pos + k*span + tick, r[0], gate, velocity, r[1], 64}));
                }
            }
        }
        require (notes.size () > before, "empty_pattern");
        pos += span * count;
    }
    // One edit and one collision check, including hidden source notes.
    note_batch (Json {{"op","music.notes"},{"mode","insert"},{"before",Json::array ()},
                      {"after",std::move (notes)}}, clip, revision);
}
