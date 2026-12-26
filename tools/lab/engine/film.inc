// SPDX-License-Identifier: GPL-3.0-or-later
// VIDEO-04. Included in Surface, exclusively on the stopped owner thread.
// Only the first bind imports PCM. Later conform operations reference the same
// stereo sources, including when a cut is undone. The snapshot itself commits
// the exact immutable FilmCraft document and the matching playlist together.
void film_sync (Json const& token) {
    require (requested_scene < 0 && !capture && stopped (), "stop_first");
    require (token.is_string ());
    auto key = token.get<std::string> ();
    require (key.size () == 16 && key.find_first_not_of ("0123456789abcdef") == std::string::npos);
    auto doc = file.path ().parent_path () / ("DAWLab-Video-" + key + ".fcproj");
    require (!fs::is_symlink (doc) && fs::is_regular_file (doc) && fs::hard_link_count (doc) == 1, "film_missing");
    auto map = doc;
    map.replace_extension (".json");
    require (!fs::is_symlink (map) && fs::is_regular_file (map) && fs::hard_link_count (map) == 1
             && fs::file_size (map) <= 1024 * 1024, "film_map");
    std::ifstream input (map);
    auto job = Json::parse (input, nullptr, false);
    require (job.is_object () && job.contains ("end") && job["end"].is_number_unsigned ()
             && job.contains ("audio") && job["audio"].is_array () && job["audio"].size () <= 4096);
    require (job.contains ("sha256") && job["sha256"].is_string () && job["sha256"].get<std::string> ().size () == 64);
    auto end = job["end"].get<samplepos_t> ();
    auto range = session.locations ()->session_range_location ();
    require (end > 0 && end <= 86400LL * session.sample_rate () && range && !session.current_start_sample (), "film_range");
    require (!range->locked () || end <= session.current_end_sample (), "locked_range");
    file.validate (session);
    auto node = session.extra_xml ("DAWLabFilm");
    Json binding = {{"sources", Json::object ()}, {"clips", Json::array ()}};
    std::shared_ptr<AudioTrack> track;
    std::map<std::string, SourceList> sources;
    if (node) {
        std::string text, previous;
        require (node->get_property ("key", previous) && job.value ("previous", "") == previous
                 && node->get_property ("binding", text), "film_conflict");
        binding = Json::parse (text, nullptr, false);
        require (binding.is_object () && binding["clips"].is_array () && binding["sources"].is_object (), "film_binding");
        if (binding.contains ("track")) {
            for (auto const& route : *tracks) {
                if (binding["track"] == route->id ().to_s ()) track = std::dynamic_pointer_cast<AudioTrack> (route);
            }
            require (track && track->playlist () && track->playlist ()->id ().to_s () == binding["playlist"], "film_playlist");
            Json clips = Json::array ();
            auto rows = track->playlist ()->region_list ();
            for (auto const& r : *rows) {
                auto region = std::dynamic_pointer_cast<AudioRegion> (r);
                require (region && !region->muted () && region->scale_amplitude () == 1.f, "film_playlist_changed");
                clips.push_back ({r->id ().to_s (), r->position_sample (), r->start_sample (), r->length_samples ()});
            }
            require (clips == binding["clips"], "film_playlist_changed");
        }
        for (auto it = binding["sources"].begin (); it != binding["sources"].end (); ++it) {
            require (it->is_array () && it->size () == 2, "film_binding");
            for (auto const& channel : *it) {
                require (channel.is_string (), "film_binding");
                auto src = session.source_by_id (PBD::ID (channel.get<std::string> ()));
                require (bool (std::dynamic_pointer_cast<AudioFileSource> (src)), "film_source");
                sources[it.key ()].push_back (src);
            }
        }
    } else {
        require (job.value ("previous", "").empty (), "film_conflict");
    }
    samplepos_t previous_end = 0;
    for (auto const& c : job["audio"]) {
        for (auto k : {"start", "end", "offset", "source"}) require (c.contains (k) && c[k].is_number_unsigned ());
        auto start = c["start"].get<samplepos_t> (), stop = c["end"].get<samplepos_t> (), offset = c["offset"].get<samplepos_t> ();
        require (start >= previous_end && stop > start && stop <= end && offset >= 0 && offset <= 86400LL * session.sample_rate (), "film_bounds");
        previous_end = stop;
        auto id = std::to_string (c["source"].get<uint64_t> ());
        if (node) {
            require (sources.count (id) && sources.at (id).front ()->length ().samples () >= offset + stop - start, "film_source");
        }
    }
    if (!node && !job["audio"].empty ()) {
        require (session.master_out () && session.master_out ()->n_inputs ().n_audio () == 2, "stereo_master_required");
        for (auto const& c : job["audio"]) {
            auto id = std::to_string (c["source"].get<uint64_t> ());
            if (sources.count (id)) continue;
            auto path = file.path ().parent_path () / ("DAWLab-Audio-" + key + "-" + id + ".wav");
            SoundFileInfo info {};
            std::string error;
            require (!fs::is_symlink (path) && fs::is_regular_file (path) && fs::hard_link_count (path) == 1 &&
                     AudioFileSource::get_soundfile_info (path, info, error) && info.samplerate == session.sample_rate ()
                     && info.channels == 2 && info.length >= c["end"].get<samplepos_t> () - c["start"].get<samplepos_t> ()
                     && info.length <= 86401LL * session.sample_rate (), "film_format");
            ImportStatus status {};
            status.total = status.current = 1;
            status.quality = SrcBest;
            status.paths.push_back (path);
            status.midi_track_name_source = SMFFileAndTrackName;
            session.import_files (status);
            if (status.cancel || status.sources.size () != 2) throw std::runtime_error ("film import failed");
            for (auto const& src : status.sources) {
                if (!src || src->length ().samples () != info.length) throw std::runtime_error ("film source length");
                sources[id].push_back (src);
                binding["sources"][id].push_back (src->id ().to_s ());
            }
            PBD::PropertyList whole;
            whole.add (ARDOUR::Properties::name, std::string ("Film ") + id);
            whole.add (ARDOUR::Properties::start, timecnt_t (Temporal::AudioTime));
            whole.add (ARDOUR::Properties::length, status.sources.front ()->length ());
            whole.add (ARDOUR::Properties::whole_file, true);
            if (!RegionFactory::create (status.sources, whole, true)) throw std::runtime_error ("film master failed");
        }
        await_track_cycle ();
        auto added = session.new_audio_track (2, 2, nullptr, 1, "FilmCraft", PresentationInfo::max_order, Normal, false);
        if (added.size () != 1) throw std::runtime_error ("film track creation failed");
        track = added.front ();
        connect_disk_track (track);
        if (!session.wait_for_auto_connect ()) throw std::runtime_error ("film auto-connect timeout");
        track->input ()->disconnect ();
        binding["track"] = track->id ().to_s ();
        binding["playlist"] = track->playlist ()->id ().to_s ();
        tracks = session.get_tracks ();
    }
    if (track) {
        auto list = track->playlist ();
        auto old = list->region_list ();
        // Batch change notifications. Never keep a playlist frozen on error.
        struct Batch {
            Playlist& list;
            explicit Batch (Playlist& p) : list (p) { list.freeze (); }
            ~Batch () { list.thaw (); }
        } batch (*list);
        binding["clips"] = Json::array ();
        for (auto const& r : *old) list->remove_region (r);
        for (auto const& c : job["audio"]) {
            auto start = c["start"].get<samplepos_t> (), len = c["end"].get<samplepos_t> () - start;
            auto offset = c["offset"].get<samplepos_t> ();
            auto id = std::to_string (c["source"].get<uint64_t> ());
            PBD::PropertyList props;
            props.add (ARDOUR::Properties::name, RegionFactory::new_region_name ("Film " + id));
            props.add (ARDOUR::Properties::start, timecnt_t (offset));
            props.add (ARDOUR::Properties::length, timecnt_t (len));
            props.add (ARDOUR::Properties::whole_file, false);
            auto clip = std::dynamic_pointer_cast<AudioRegion> (RegionFactory::create (sources.at (id), props, true));
            if (!clip) throw std::runtime_error ("film clip failed");
            clip->set_fade_in_active (false);
            clip->set_fade_out_active (false);
            list->add_region (clip, timepos_t (start));
            if (clip->position_sample () != start || clip->length_samples () != len || clip->start_sample () != offset)
                throw std::runtime_error ("film region mismatch");
            binding["clips"].push_back ({clip->id ().to_s (), start, offset, len});
        }
    }
    extend_range (range, end);
    node = session.extra_xml ("DAWLabFilm", true);
    node->set_property ("key", key);
    node->set_property ("sha256", job["sha256"].get<std::string> ());
    node->set_property ("binding", binding.dump ());
    session.set_dirty ();
    try {
        file.save (session);
    } catch (Rejected const&) {
        // Do not continue serving edits with a modified graph and an
        // unconfirmed disk revision. Reconnect from the saved copy.
        throw std::runtime_error ("cannot publish film snapshot");
    }
}
