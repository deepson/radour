/* SPDX-License-Identifier: GPL-3.0-or-later */

#pragma once

#include <cstddef>
#include <cstdint>
#include <functional>
#include <map>
#include <memory>
#include <string>
#include <vector>

#include <ytkmm/checkbutton.h>
#include <ytkmm/comboboxtext.h>
#include <ytkmm/entry.h>
#include <ytkmm/filechooserbutton.h>
#include <ytkmm/label.h>
#include <ytkmm/spinbutton.h>
#include <ytkmm/treeview.h>

#include "ardour_dialog.h"

#include "dub_cue_page.h"
#include "dub_draft.h"
#include "dub_navigation.h"

class DubDialog : public ArdourDialog
{
public:
	explicit DubDialog (const std::vector<Dubbing::Cue>&);
	~DubDialog () override;

	void refresh (const DubSettings&, const std::string& track_name, const std::string& id,
	              const std::vector<size_t>& indices, bool inherited = false, bool applied = false);
	void track_renamed (const std::string& track_name);
	void refresh_rows (const std::vector<size_t>& indices);
	void focus_cue (const Dubbing::Cursor&);
	void message (const std::string&);

	std::function<void (const DubSettings&, bool clear)> apply;
	std::function<void (bool project)>                   switch_scope;
	/* -1/+1: previous/next, 0: locate, 2: select range.
	 * The index refers to all, not to the filtered list. SIZE_MAX means no row.
	 */
	std::function<void (int op, size_t index, const std::vector<size_t>& results)> navigate;

private:
	Dubbing::CuePage _columns;

	Gtk::ComboBoxText      _scope;
	Gtk::Label             _track;
	Gtk::FileFilter        _filter;
	Gtk::FileChooserButton _file;
	Gtk::Button            _reload;
	Gtk::Entry             _pattern;
	Gtk::Label             _pattern_hint;
	Gtk::CheckButton       _auto_match;
	Gtk::CheckButton       _visible;
	Gtk::CheckButton       _lane;
	Gtk::SpinButton        _preroll;
	Gtk::SpinButton        _offset;
	Gtk::Button            _apply;
	Gtk::Button            _remove;
	Gtk::Button            _discard;
	Gtk::Button            _csv, _srt;
	Gtk::Label             _status;
	Gtk::TreeView          _view;
	Gtk::Entry             _text_search, _actor_search;
	Gtk::Button            _clear_search;
	Gtk::CheckButton       _follow;
	Gtk::SpinButton        _page;
	Gtk::Label             _pages;
	Gtk::Button            _previous;
	Gtk::Button            _next;
	Gtk::Button            _range;

	DubSettings         _saved;
	bool                _refreshing = false;
	bool                _has_target = false;
	bool                _inherited = false;
	Glib::ustring       _saved_preroll_text;
	Glib::ustring       _saved_offset_text;
	std::string         _summary;
	std::string         _path;
	std::string         _key;
	std::map<std::string, DubDraft> _drafts;

	const std::vector<Dubbing::Cue>& _rows;
	Dubbing::CueBook _book;
	Gtk::Entry* _enter_from = nullptr;
	sigc::connection _debounce, _scan, _clock;
	size_t _current_page = 0;
	size_t _active = SIZE_MAX;
	Dubbing::Cursor _focus;
	bool _pending = false;

	struct ExportUI;
	std::unique_ptr<ExportUI> _export;
	bool can_export () const;
	void update_export ();
	void cancel_export ();
	void choose_export (bool srt);
	void export_response (int);
	void write_export (bool confirmed);

	void on_map () override;
	void on_unmap () override;
	void restore (const DubDraft*);
	void schedule_search ();
	void search ();
	bool scan ();
	void enter_results ();
	void browse (size_t id);
	bool result_key (GdkEventKey*);
	void show_page (size_t);
	void set_weight (size_t, int);
	bool follow ();

	DubSettings settings () const;
	bool        edited (const DubSettings&) const;
	void        changed ();
	void        submit (bool clear, bool reload = false);
	void        jump (int op, const Gtk::TreePath& path = Gtk::TreePath ());
};
