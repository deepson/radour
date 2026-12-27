// SPDX-License-Identifier: GPL-3.0-or-later
// One command owner, one freshly allocated mono Take. Never used after
// transport starts. Discarding this witness does not change the Session.
struct NewTakePreflight {
	explicit NewTakePreflight (Session& s) : session (s) {}

	// New IDs are issued under PBD's counter lock. Put the fence directly
	// before new_audio_track, with no scan of the existing source map.
	void begin () {
		identified = false;
		fence.reset ();
		active = true;
	}

	void remember (std::shared_ptr<AudioTrack> const& added) {
		identified = false;
		if (!active || !added || &added->session () != &session || added->n_inputs ().n_audio () != 1) return;
		auto p = added->playlist ();
		auto w = added->write_source (0);
		if (!p || !w || !(fence < added->id () && fence < p->id () && fence < w->id ())) return;
		track = added;
		playlist = p;
		writer = w;
		track_id = added->id ();
		playlist_id = p->id ();
		writer_id = w->id ();
		playlist_name = p->name ();
		group = p->pgroup_id ();
		path = w->path ();
		flags = w->flags ();
		identified = pristine (p, w);
	}

	// remove_routes drops the graph; the caller must also release its
	// own track/lane references. Only the two registries should remain.
	bool ready () const {
		return !identified || (track.expired () && playlist.use_count () <= 1 && writer.use_count () <= 1);
	}

	bool retire () const {
		if (!active) return true;
		if (!identified || !ready () || session.deletion_in_progress () || !session.transport_stopped () ||
		    session.locate_pending () || session.global_locate_pending () || session.have_rec_enabled_track () ||
		    session.record_status () != Disabled || session.route_by_id (track_id)) return false;
		auto p = playlist.lock ();
		auto w = writer.lock ();
		if (!p || !w || p.use_count () != 2 || w.use_count () != 2 ||
		    session.playlists ()->by_id (playlist_id) != p || session.source_by_id (writer_id) != w ||
		    !pristine (p, w) || p->used ()) return false;

		// AudioFileSource's destructor can unlink both the source path and
		// the peak path. A stub never owned either file, even if a different
		// process has created one since preflight. Disable that side effect
		// before any detach and retain both entries on an ambiguous path.
		w->mark_nonremovable ();
		struct stat st {};
		if (::lstat (path.c_str (), &st) == 0 || errno != ENOENT) return false;
		if (!session.playlists ()->suspend_unused (p)) return false;
		// False keeps the session's undo history. remove_source skips
		// saving the session for an empty source.
		session.remove_source (w, false);
		return !session.source_by_id (writer_id);
	}

private:
	bool pristine (std::shared_ptr<Playlist> const& p, std::shared_ptr<AudioFileSource> const& w) const {
		return &p->session () == &session && &w->session () == &session &&
		       p->id () == playlist_id && p->get_orig_track_id () == track_id && p->data_type () == DataType::AUDIO &&
		       p->name () == playlist_name && p->pgroup_id () == group &&
		       !p->shared () && !p->hidden () && !p->frozen () && p->empty () && p->all_regions_empty () &&
		       w->id () == writer_id && w->path () == path && !path.empty () && w->within_session () &&
		       w->channel () == 0 && w->flags () == flags && w->writable () && w->removable () &&
		       w->empty () && w->use_count () == 0;
	}

	Session& session;
	PBD::ID fence {0}, track_id {0}, playlist_id {0}, writer_id {0};
	std::weak_ptr<AudioTrack> track;
	std::weak_ptr<Playlist> playlist;
	std::weak_ptr<AudioFileSource> writer;
	std::string playlist_name, group, path;
	Source::Flag flags = Source::Flag (0);
	bool active = false;
	bool identified = false;
};
