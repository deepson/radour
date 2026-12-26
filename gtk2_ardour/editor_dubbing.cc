/* DAW Lab. Subtitle editor controller. SPDX-License-Identifier: GPL-3.0-or-later */
#include <algorithm>
#include <cmath>
#include <fstream>
#include <map>
#include <memory>
#include <utility>
#include <tuple>
#include <set>
#include <glib.h>

#include "ardour/route.h"
#include "ardour/session.h"
#include "ardour/session_object.h"
#include "ardour/subtitle_command.h"
#include "pbd/xml++.h"
#include "audio_time_axis.h"
#include "dub_dialog.h"
#include "dub_navigation.h"
#include "editor.h"
#include "gui_thread.h"
#include "selection.h"
#ifdef DAWLAB_VIDEO
#include "lab_monitor.h"
#endif

namespace {
constexpr size_t max_document = 32 * 1024 * 1024;
constexpr char xml_name[] = "DAWLabSubtitles";
using Rows = std::vector<Dubbing::Cue>;
using Indices = std::vector<size_t>;

std::string
folded (const std::string& value)
{
	if (!g_utf8_validate (value.c_str (), value.size (), nullptr)) {
		return {};
	}
	gchar* folded = g_utf8_casefold (value.c_str (), value.size ());
	gchar* normalized = g_utf8_normalize (folded, -1, G_NORMALIZE_ALL_COMPOSE);
	std::string result (g_strstrip (normalized));
	g_free (normalized);
	g_free (folded);
	return result;
}

bool
read_document (const std::string& path, std::string& data, std::string& error)
{
	if (!g_file_test (path.c_str (), G_FILE_TEST_IS_REGULAR)) {
		error = "Файл недоступен. Выберите локальный файл субтитров.";
		return false;
	}
	std::ifstream in (path.c_str (), std::ios::binary | std::ios::ate);
	const auto size = in.tellg ();
	if (size <= 0 || size > std::streamoff (max_document)) {
		error = "Нужен непустой файл размером до 32 МиБ.";
		return false;
	}
	data.resize (static_cast<size_t> (size));
	if (!in.seekg (0).read (&data[0], size)) {
		error = "Не удалось прочитать файл субтитров.";
		return false;
	}
	return true;
}

void
encode_settings (XMLNode& node, const DubSettings& state)
{
	node.set_property ("pattern", state.pattern);
	node.set_property ("lead-ms", state.preroll_ms);
	node.set_property ("offset-ms", state.offset_ms);
	node.set_property ("match", state.auto_match);
	node.set_property ("lane", state.lane);
	node.set_property ("visible", state.visible);
}

DubSettings
decode_settings (const XMLNode& node)
{
	DubSettings state;
	node.get_property ("pattern", state.pattern);
	node.get_property ("lead-ms", state.preroll_ms);
	node.get_property ("offset-ms", state.offset_ms);
	node.get_property ("match", state.auto_match);
	node.get_property ("lane", state.lane);
	node.get_property ("visible", state.visible);
	state.preroll_ms = std::clamp<int64_t> (state.preroll_ms, 0, 30000);
	state.offset_ms = std::clamp<int64_t> (state.offset_ms, -86400000, 86400000);
	return state;
}

std::string
route_id (AudioTimeAxisView* track)
{
	return track ? track->route ()->id ().to_s () : std::string ();
}
} // namespace

/* Owned by Editor for exactly one session. All changes happen on the GUI
 * thread, never in the audio/transport callback. No synthetic audio regions. */
struct Editor::DubController : sigc::trackable {
	Editor& editor;
	DubSettings defaults;
	using Overrides = std::map<std::string, DubSettings>;
	Overrides overrides;
	std::string revision;
	std::string document_id;
	PBD::ScopedConnection history;
	std::map<std::string, Indices> roles;
	/* Multiple tracks with the same filter share the sorted index. Applying
	 * settings invalidates it. Stepping must not recompile a regex. */
	using Filter = std::tuple<std::string, std::string, int64_t>;
	std::map<Filter, Indices> filtered;
	const Indices empty;
#ifdef DAWLAB_VIDEO
	std::unique_ptr<LabMonitor> monitor;
#endif
	std::string raw;
	Rows rows;
	std::unique_ptr<DubDialog> dialog; // borrows rows until dialog destruction
	bool project = false;
	std::string selected;
	std::string notice;
	struct TrackWatch : sigc::trackable {
		PBD::ScopedConnection name;
	};
	std::map<std::string, std::unique_ptr<TrackWatch>> watchers;
	std::map<std::string, Dubbing::Cursor> cursors;

	explicit DubController (Editor& e) : editor (e)
	{
		session ().history ().EndUndoRedo.connect (history, invalidator (*this), [this] {
			if (!session ().deletion_in_progress () && revision != stamp ("revision")) {
				load ();
			}
		}, gui_context ());
	}

	std::string stamp (const char* key) const
	{
		std::string value;
		const auto* xml = session ().extra_xml (xml_name);
		if (xml) {
			xml->get_property (key, value);
		}
		return value;
	}

	ARDOUR::Session& session () const { return *editor._session; }

	AudioTimeAxisView* active () const
	{
		const auto& selected_tracks = editor.selection->tracks;
		for (auto i = selected_tracks.rbegin (); i != selected_tracks.rend (); ++i) {
			auto* audio = dynamic_cast<AudioTimeAxisView*> (*i);
			if (audio && audio->is_audio_track ()) {
				return audio;
			}
		}
		return nullptr;
	}

	DubSettings settings (AudioTimeAxisView* track) const
	{
		auto found = overrides.find (route_id (track));
		DubSettings state = found == overrides.end () ? defaults : found->second;
		state.path = defaults.path;
		state.project = !track;
		return state;
	}

	void index_roles ()
	{
		roles.clear ();
		for (size_t i = 0; i < rows.size (); ++i) {
			if (!rows[i].actor.empty ()) {
				roles[folded (rows[i].actor)].push_back (i);
			}
		}
	}

	const Indices& matches (AudioTimeAxisView* track, const DubSettings& state)
	{
		if (rows.empty ()) {
			return empty;
		}
		const auto role = track && state.auto_match && state.pattern.empty () ? roles.find (folded (track->route ()->name ())) : roles.end ();
		Filter key {state.pattern, role == roles.end () ? "" : role->first, state.offset_ms};
		auto previous = filtered.find (key);
		if (previous != filtered.end ()) {
			return previous->second;
		}
		Indices ids;
		if (role != roles.end ()) {
			ids = role->second;
		} else {
			std::string error;
			if (!Dubbing::filter (state.pattern, rows, ids, error)) {
				notice = error;
				return empty;
			}
		}
		ids.erase (std::remove_if (ids.begin (), ids.end (), [&] (size_t i) {
			return rows[i].end_ms + state.offset_ms <= 0;
		}), ids.end ());
		return filtered.emplace (std::move (key), std::move (ids)).first->second;
	}

	static std::unique_ptr<XMLNode> encode (const DubSettings& state, const Overrides& tracks, const std::string& data)
	{
		auto root = std::make_unique<XMLNode> (xml_name);
		root->set_property ("version", 1);
		if (!state.path.empty ()) {
			root->set_property ("source", state.path);
			encode_settings (*root, state);
			/* Only import/replacement supplies data. History reuses existing
			 * chunks for settings edits. Keep below libxml's text node limit. */
			constexpr size_t block = 192 * 1024;
			for (size_t offset = 0; offset < data.size (); offset += block) {
				gchar* bytes = g_base64_encode (reinterpret_cast<const guchar*> (data.data () + offset), std::min (block, data.size () - offset));
				root->add_child ("Chunk")->add_content (bytes);
				g_free (bytes);
			}
			for (const auto& pair : tracks) {
				XMLNode* node = root->add_child ("Track");
				node->set_property ("id", pair.first);
				encode_settings (*node, pair.second);
			}
		}
		return root;
	}

	bool decode (const XMLNode& xml)
	{
		/* Do not reopen paths supplied by a session or its history. */
		std::string bytes;
		for (const auto* chunk : xml.children ("Chunk")) {
			gsize count = 0;
			const auto& value = chunk->child_content ();
			if (value.size () > 262144) {
				notice = "Повреждён фрагмент субтитров.";
				return false;
			}
			auto* data = g_base64_decode (value.c_str (), &count);
			if (!count || count > max_document - bytes.size ()) {
				g_free (data);
				notice = "Недопустимый размер встроенных субтитров.";
				return false;
			}
			bytes.append (reinterpret_cast<char*> (data), count);
			g_free (data);
		}
		Rows parsed;
		if (!Dubbing::parse (bytes, parsed, notice)) {
			return false;
		}
		raw.swap (bytes);
		rows.swap (parsed);
		index_roles ();
		return true;
	}

	void changed (bool applied = false)
	{
		revision = stamp ("revision");
		document_id = stamp ("document-id");
		cursors.clear ();
#ifdef DAWLAB_VIDEO
		if (monitor) {
			monitor->set_subtitles (raw, defaults.offset_ms);
		}
#endif
		paint ();
		if (dialog && dialog->get_visible ()) {
			refresh (applied);
		}
	}

	void load ()
	{
		const auto* xml = session ().extra_xml (xml_name);
		notice.clear ();
		overrides.clear ();
		defaults = DubSettings ();
		std::string path;
		const bool supported = xml && xml->has_property_with_value ("version", "1");
		if (xml && !supported) {
			notice = "Неизвестная версия встроенных субтитров. Данные оставлены без изменений.";
		}
		const bool reuse = !raw.empty () && !document_id.empty () && document_id == stamp ("document-id");
		if (supported && xml->get_property ("source", path) && (reuse || decode (*xml))) {
			defaults = decode_settings (*xml);
			defaults.path = path;
			for (const auto* node : xml->children ("Track")) {
				std::string id;
				if (node->get_property ("id", id) && !id.empty ()) {
					overrides[id] = decode_settings (*node);
				}
			}
		} else {
			raw.clear ();
			roles.clear ();
			rows.clear ();
		}
		if (xml || !revision.empty ()) {
			changed ();
		}
	}

	void draw_track (AudioTimeAxisView* track)
	{
		const auto state = settings (track);
		const auto& ids = state.visible ? matches (track, state) : empty;
		track->set_dub_cues (rows, ids, state.offset_ms, state.lane);
	}

	void renamed (const std::string& id)
	{
		for (auto* view : editor.track_views) {
			auto* track = dynamic_cast<AudioTimeAxisView*> (view);
			if (!track || !track->is_audio_track () || route_id (track) != id) {
				continue;
			}
			const auto state = settings (track);
			const bool changed = state.auto_match && state.pattern.empty ();
			if (changed) {
				cursors.erase (id);
				draw_track (track);
				editor.queue_redisplay_track_views ();
			}
			if (dialog && dialog->get_visible () && !project && selected == id) {
				dialog->track_renamed (track->route ()->name ());
				if (changed) {
					dialog->refresh_rows (matches (track, state));
				}
			}
			break;
		}
	}

	void paint (bool topology_only = false)
	{
		if (!topology_only) {
			filtered.clear ();
		}
		std::set<std::string> present;
		for (auto* view : editor.track_views) {
			auto* track = dynamic_cast<AudioTimeAxisView*> (view);
			if (!track || !track->is_audio_track ()) {
				continue;
			}
			const auto id = route_id (track);
			present.insert (id);
			if (watchers.find (id) == watchers.end ()) {
				auto watch = std::make_unique<TrackWatch> ();
				track->route ()->PropertyChanged.connect (watch->name, invalidator (*watch),
					[this, id] (const PBD::PropertyChange& p) {
						if (p.contains (ARDOUR::Properties::name)) {
							renamed (id);
						}
					}, gui_context ());
				watchers.emplace (id, std::move (watch));
			} else if (topology_only) {
				continue;
			}
			draw_track (track);
		}
		for (auto it = watchers.begin (); it != watchers.end ();) {
			if (present.count (it->first)) {
				++it;
			} else {
				cursors.erase (it->first);
				// The command prunes vanished IDs on every commit and replay.
				// Do not mutate session XML from a view topology callback.
				overrides.erase (it->first);
				it = watchers.erase (it);
			}
		}
		editor.queue_redisplay_track_views ();
	}

	void refresh (bool applied = false)
	{
		if (!dialog) {
			return;
		}
		auto* track = active ();
		selected = route_id (track);
		auto* target = project ? nullptr : track;
		DubSettings state = settings (target);
		state.project = project;
		const bool inherited = target && !overrides.count (selected);
		const auto& ids = !project && !target ? empty : matches (target, state);
		dialog->refresh (state, track ? track->route ()->name () : "", selected, ids, inherited, applied);
		const auto it = cursors.find (route_id (target));
		if (it != cursors.end ()) {
			dialog->focus_cue (it->second);
		}
		if (!notice.empty ()) {
			dialog->message (notice);
			notice.clear ();
		}
	}

	void apply (DubSettings state, bool clear)
	{
		auto* track = active ();
		if (!state.project && (!track || selected != route_id (track))) {
			refresh ();
			return;
		}
		if (session ().actively_recording ()) {
			dialog->message ("Завершите запись перед изменением субтитров.");
			return;
		}
		auto next_defaults = defaults;
		auto next_overrides = overrides;
		Rows next;
		std::string bytes;
		std::string warning;
		bool replace = false;
		if (clear) {
			if (state.project) {
				next_overrides.clear ();
				next_defaults = DubSettings ();
				replace = true;
			} else {
				next_overrides.erase (selected);
			}
		} else {
			std::string error;
			Indices test;
			const bool read = state.reload || state.path != defaults.path || rows.empty ();
			if (read && (!read_document (state.path, bytes, error) || !Dubbing::parse (bytes, next, error))) {
				dialog->message (error);
				return;
			}
			warning = error;
			if (!Dubbing::filter (state.pattern, read ? next : rows, test, error)) {
				dialog->message (error);
				return;
			}
			if (read) {
				if (rows.empty () && !state.project) {
					next_defaults.visible = false;
				}
				next_defaults.path = state.path;
				replace = bytes != raw;
				if (!replace) {
					bytes.clear ();
				}
			}
			state.reload = false;
			if (state.project) {
				next_defaults = state;
			} else {
				next_overrides[selected] = state;
			}
		}
		const char* label = replace ? (clear ? "Удалить субтитры" : "Загрузить субтитры")
		                            : (state.project ? "Настроить субтитры проекта" : "Настроить реплики дорожки");
		auto xml = encode (next_defaults, next_overrides, bytes);
		if (!ARDOUR::SubtitleCommand::commit (session (), std::move (xml), !replace && !raw.empty (), label)) {
			dialog->message ("Не удалось изменить субтитры. Проверьте права на запись и завершите текущую операцию.");
			return;
		}
		if (replace) {
			raw.swap (bytes);
			rows.swap (next);
			index_roles ();
		}
		defaults = std::move (next_defaults);
		overrides.swap (next_overrides);
		notice = warning;
		changed (true);
	}

	void show (bool whole)
	{
		project = whole;
		if (!dialog) {
			dialog.reset (new DubDialog (rows));
			dialog->set_session (&session ());
			dialog->apply = [this] (const DubSettings& state, bool clear) { apply (state, clear); };
			dialog->switch_scope = [this] (bool whole) { project = whole; refresh (); };
			dialog->navigate = [this] (int op, size_t index, const Indices& results) {
				if (!project && selected != route_id (active ())) {
					refresh ();
					return;
				}
				step (op, project, index, &results);
			};
		}
		refresh ();
		dialog->show ();
		dialog->present ();
	}

	void step (int op, bool whole, size_t index = SIZE_MAX, const Indices* results = nullptr)
	{
		auto* track = whole ? nullptr : active ();
		if (rows.empty () || (!whole && !track)) {
			show (whole);
			return;
		}
		/* Auto Play plus a globally armed transport would start a take.
		 * Range selection alone does not move the transport. */
		if (session ().actively_recording () || (op != 2 && session ().get_record_enabled ())) {
			if (dialog) {
				dialog->message ("Переход заблокирован. Отключите общую готовность к записи.");
			}
			return;
		}
		const auto state = settings (track);
		const auto& scope = matches (track, state);
		/* Local search narrows dialog actions only. Editor shortcuts still
		 * operate on the full saved project or track filter. */
		const auto& ids = results ? *results : scope;
		const auto rate = session ().sample_rate ();
		const int64_t pos = std::llround (session ().transport_sample () * 1000.0 / rate);
		const int64_t now = g_get_monotonic_time () / 1000;
		auto& cursor = cursors[route_id (track)];
		if (index == SIZE_MAX) {
			index = cursor.choose (rows, ids, op, pos, state.offset_ms, state.preroll_ms, now);
		}
		if (index >= rows.size () || !std::binary_search (ids.begin (), ids.end (), index) ||
		    (results && !std::binary_search (scope.begin (), scope.end (), index))) {
			if (dialog) {
				dialog->message (ids.empty () ? "Нет подходящих реплик."
				                 : op == 3 ? "Сначала выберите реплику." : "Граница списка реплик.");
			}
			return;
		}
		/* The selection operation may synchronously refresh the dialog. */
		const size_t number = std::lower_bound (ids.begin (), ids.end (), index) - ids.begin () + 1;
		const size_t count = ids.size ();
		const auto span = Dubbing::span (rows[index], state.offset_ms, state.preroll_ms);
		auto sample = [rate] (int64_t ms) -> ARDOUR::samplepos_t { return std::llround (ms * (rate / 1000.0)); };
		cursor = {index, pos, now, op == 2};
		const auto requested = cursor;
		if (op == 2) {
			editor.begin_reversible_selection_op ("Выделить реплику");
			editor.set_mouse_mode (Editing::MouseRange, false);
			if (track) {
				editor.selection->set (track);
			}
			editor.selection->set (Temporal::timepos_t (sample (span.start)), Temporal::timepos_t (sample (span.end)));
			editor.commit_reversible_selection_op ();
		} else {
			session ().request_locate (sample (span.locate));
		}
		const auto dest = sample (op == 2 ? span.start : span.locate);
		const auto page = editor.current_page_samples ();
		const auto left = editor._leftmost_sample;
		const auto line = sample (span.start);
		if (editor.smooth_follow_enabled ()) {
			editor.cancel_smooth_follow ();
			editor._smooth_follow.seek_cue (left, page, dest, line, g_get_monotonic_time ());
		} else if (dest < left || line - left >= page) {
			editor.center_screen (dest >= left && dest - left < page ? line : dest);
		}
		for (auto* view : editor.track_views) {
			if (auto* audio = dynamic_cast<AudioTimeAxisView*> (view)) {
				audio->set_active_dub_cue (whole || audio == track ? index : SIZE_MAX);
			}
		}
		if (dialog && dialog->get_visible () && project == whole) {
			dialog->focus_cue (requested);
			dialog->message (std::to_string (number)
			                 + " / " + std::to_string (count) + "   " + rows[index].text);
		}
	}
};

void Editor::dub_reset ()
{
	delete _dub;
	_dub = nullptr;
}

void Editor::dub_load ()
{
	dub_reset ();
	_dub = new DubController (*this);
	_dub->load ();
}

void Editor::dub_show ()
{
	if (_dub) {
		_dub->show (!_dub->active ());
	}
}

void Editor::dub_monitor ()
{
	if (!_dub) {
		return;
	}
#ifdef DAWLAB_VIDEO
	if (!_dub->monitor) {
		_dub->monitor.reset (new LabMonitor (*_session));
	}
	_dub->monitor->set_subtitles (_dub->raw, _dub->defaults.offset_ms);
	_dub->monitor->present ();
#else
	_dub->notice = "Эта сборка без видеомонитора. Требуются FFmpeg и libass.";
	_dub->show (true);
#endif
}

void Editor::dub_step (int operation, bool project)
{
	if (_dub) {
		_dub->step (operation, project);
	}
}

void Editor::dub_tracks_changed ()
{
	if (_dub && !_dub->rows.empty ()) {
		_dub->paint (true);
	}
}

// A manual ruler click or playhead drag invalidates both project and
// per-track anchors, even inside a long cue containing shorter lines.
// Do not use Session::Located: repeated cue steps can target one sample.
void Editor::dub_manual_locate ()
{
	if (!_dub || _dub->cursors.empty ()) {
		return;
	}
	_dub->cursors.clear ();
	if (_dub->dialog) {
		_dub->dialog->focus_cue (Dubbing::Cursor {});
	}
	for (auto* view : track_views) {
		if (auto* audio = dynamic_cast<AudioTimeAxisView*> (view)) {
			audio->set_active_dub_cue (SIZE_MAX);
		}
	}
}

void Editor::dub_selection_changed ()
{
	if (_dub && _dub->dialog && _dub->dialog->get_visible () && !_dub->project && _dub->selected != route_id (_dub->active ())) {
		_dub->refresh ();
	}
}
