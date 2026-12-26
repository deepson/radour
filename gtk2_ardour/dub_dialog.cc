/* SPDX-License-Identifier: GPL-3.0-or-later */

#include <algorithm>
#include <cmath>

#include <glibmm/main.h>
#include <ydk/gdkkeysyms.h>
#include <ytkmm/accelgroup.h>
#include <ytkmm/cellrenderertext.h>
#include <ytkmm/filechooserdialog.h>
#include <ytkmm/messagedialog.h>
#include <ytkmm/scrolledwindow.h>
#include <ytkmm/table.h>

#include "pbd/unwind.h"

#include "ardour/session.h"
#include "dub_dialog.h"
#include "dub_export.h"

namespace {

bool
subtitle_file (const std::string& path)
{
	if (path.size () < 4) {
		return false;
	}
	const char* ext = path.c_str () + path.size () - 4;
	return !g_ascii_strcasecmp (ext, ".ass") || !g_ascii_strcasecmp (ext, ".ssa") || !g_ascii_strcasecmp (ext, ".srt");
}

} // namespace

/* Owned by this session's dialog. Signal responses avoid a nested main
 * loop retaining references across a session close or a changed filter. */
struct DubDialog::ExportUI {
	std::string folder;
	Gtk::FileChooserDialog chooser;
	Gtk::MessageDialog confirm;
	Dubbing::Export::Destination target;
	bool srt = false;

	explicit ExportUI (DubDialog& parent)
		: chooser (parent, "", Gtk::FILE_CHOOSER_ACTION_SAVE)
		, confirm (parent, "Заменить существующий файл?", false, Gtk::MESSAGE_WARNING, Gtk::BUTTONS_NONE, true)
	{
		chooser.set_local_only (true);
		chooser.set_modal (true);
		chooser.signal_current_folder_changed ().connect ([this] () {
			const auto current = chooser.get_current_folder ();
			if (!current.empty ()) {
				folder = current.raw ();
			}
		});
		chooser.set_do_overwrite_confirmation (false); // confirm the final name including the extension
		chooser.add_button ("Отмена", Gtk::RESPONSE_CANCEL);
		chooser.add_button ("Сохранить", Gtk::RESPONSE_ACCEPT);
		chooser.set_default_response (Gtk::RESPONSE_ACCEPT);
		chooser.signal_response ().connect (sigc::mem_fun (parent, &DubDialog::export_response));
		confirm.add_button ("Отмена", Gtk::RESPONSE_CANCEL);
		confirm.add_button ("Заменить", Gtk::RESPONSE_ACCEPT);
		confirm.set_default_response (Gtk::RESPONSE_CANCEL);
		confirm.signal_response ().connect ([this, &parent] (int response) {
			if (!confirm.get_visible ()) {
				return;
			}
			confirm.hide ();
			if (response == Gtk::RESPONSE_ACCEPT) {
				parent.write_export (true);
			}
		});
	}
};

DubDialog::DubDialog (const std::vector<Dubbing::Cue>& rows)
	: ArdourDialog ("Реплики", false)
	, _file ("Выберите файл субтитров")
	, _reload ("Пе_речитать", true)
	, _auto_match ("_Имя дорожки = роль", true)
	, _visible ("Показать на _таймлайне", true)
	, _lane ("Отдельная по_лоса реплик", true)
	, _apply ("_Применить", true)
	, _remove ("_Убрать", true)
	, _discard ("Сбросить")
	, _csv ("CSV…")
	, _srt ("SRT…")
	, _clear_search ("Очистить")
	, _follow ("Следить")
	, _previous ("Пр_едыдущая", true)
	, _next ("_Следующая", true)
	, _range ("_Выделить диапазон", true)
	, _rows (rows)
	, _book (rows)
{
	using namespace Gtk;
	set_default_size (780, 520);
	get_vbox ()->set_spacing (8);

	Table* form = manage (new Table (3, 2, false));
	form->set_row_spacings (6);
	form->set_col_spacings (12);
	auto field = [form] (int row, const char* title, Widget& widget, Widget& target) {
		Label* label = manage (new Label (title, ALIGN_LEFT, ALIGN_CENTER, true));
		label->set_mnemonic_widget (target);
		form->attach (*label, 0, 1, row, row + 1, FILL, FILL);
		form->attach (widget, 1, 2, row, row + 1, FILL | EXPAND, FILL);
	};
	get_vbox ()->pack_start (*form, PACK_SHRINK);

	_scope.append ("Активная дорожка");
	_scope.append ("Проект");
	_track.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
	_track.set_ellipsize (Pango::ELLIPSIZE_END);
	HBox* scope = manage (new HBox (false, 12));
	scope->pack_start (_scope, PACK_SHRINK);
	scope->pack_start (_track);
	field (0, "Прив_язка", *scope, _scope);

	_file.set_local_only (true);
	_filter.set_name ("Субтитры ASS, SSA и SRT");
	_filter.add_custom (FILE_FILTER_FILENAME, [] (const FileFilter::Info& info) { return subtitle_file (info.filename); });
	_file.add_filter (_filter);
	_reload.set_tooltip_text ("Перечитать файл с диска и применить параметры.");
	HBox* file = manage (new HBox (false, 8));
	file->pack_start (_file);
	file->pack_start (_reload, PACK_SHRINK);
	field (1, "_Файл субтитров", *file, _file);

	_pattern.set_tooltip_text ("Регулярное выражение для поля роли, например ^(Анна|Маша)$. Указанный фильтр имеет приоритет над именем дорожки.");
	HBox* actor = manage (new HBox (false, 12));
	actor->pack_start (_pattern);
	actor->pack_start (_pattern_hint, PACK_SHRINK);
	field (2, "_Говорящий (regex)", *actor, _pattern);

	_lane.set_tooltip_text ("Показывать реплики вдоль нижнего края дорожки.");
	HBox* options = manage (new HBox (false, 16));
	options->pack_start (_auto_match, PACK_SHRINK);
	options->pack_start (_visible, PACK_SHRINK);
	options->pack_start (_lane, PACK_SHRINK);
	get_vbox ()->pack_start (*options, PACK_SHRINK);

	_preroll.set_range (0, 30);
	_preroll.set_increments (0.1, 1);
	_preroll.set_digits (1);
	_preroll.set_numeric (true);
	_preroll.set_tooltip_text ("На сколько секунд раньше начала реплики устанавливать курсор. Воспроизведение зависит от настройки «Автовоспр.».");
	_offset.set_range (-86400, 86400);
	_offset.set_increments (0.001, 1);
	_offset.set_digits (3);
	_offset.set_numeric (true);
	_offset.set_width_chars (11);
	_offset.set_tooltip_text ("Сдвиг всех реплик до 24 часов в обе стороны. Положительные значения сдвигают их позже.");
	Label* preroll_label = manage (new Label ("_Опережение, с", true));
	Label* offset_label  = manage (new Label ("С_двиг субтитров, с", true));
	preroll_label->set_mnemonic_widget (_preroll);
	offset_label->set_mnemonic_widget (_offset);
	HBox* timing = manage (new HBox (false, 8));
	timing->pack_start (*preroll_label, PACK_SHRINK);
	timing->pack_start (_preroll, PACK_SHRINK);
	timing->pack_start (*offset_label, PACK_SHRINK, 4);
	timing->pack_start (_offset, PACK_SHRINK);
	get_vbox ()->pack_start (*timing, PACK_SHRINK);

	_status.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
	_status.set_ellipsize (Pango::ELLIPSIZE_END);
	_status.set_single_line_mode (true);
	HBox* actions = manage (new HBox (false, 8));
	actions->pack_start (_status);
	_csv.set_tooltip_text ("Сохранить лист записи со всех страниц поиска в CSV.");
	_srt.set_tooltip_text ("Сохранить все найденные реплики со сдвигом в SRT.");
	_csv.signal_clicked ().connect ([this] () { choose_export (false); });
	_srt.signal_clicked ().connect ([this] () { choose_export (true); });
	actions->pack_start (_csv, PACK_SHRINK);
	actions->pack_start (_srt, PACK_SHRINK);
	_discard.set_tooltip_text ("Отменить неприменённые изменения параметров в этой области.");
	actions->pack_start (_discard, PACK_SHRINK);
	actions->pack_start (_remove, PACK_SHRINK);
	actions->pack_start (_apply, PACK_SHRINK);
	get_vbox ()->pack_start (*actions, PACK_SHRINK);

	/* Keep the cost of sizing the view independent of the number of cues. */
	int width, height;
	_view.create_pango_layout ("-000:00:00.000")->get_pixel_size (width, height);
	auto column = [this, width] (const char* title, TreeModelColumn<std::string>& data, bool expand = false) {
		int             pos = _view.append_column (title, data) - 1;
		TreeViewColumn* col = _view.get_column (pos);
		col->set_sizing (TREE_VIEW_COLUMN_FIXED);
		col->set_fixed_width (width + 16);
		col->set_resizable (true);
		col->set_expand (expand);
		CellRendererText* cell = dynamic_cast<CellRendererText*> (_view.get_column_cell_renderer (pos));
		col->add_attribute (cell->property_weight (), _columns.weight);
		cell->property_ellipsize () = Pango::ELLIPSIZE_END;
		cell->property_single_paragraph_mode () = true;
	};
	column ("Начало", _columns.start);
	column ("Конец", _columns.end);
	column ("Роль", _columns.actor);
	column ("Реплика", _columns.text, true);
	_view.set_fixed_height_mode (true);
	_view.set_model (_columns.model);
	_view.set_enable_search (false);
	_view.set_rules_hint (true);
	_next.set_tooltip_text ("Следующая реплика в результатах поиска. Для перехода к строке нажмите Enter или дважды щёлкните по ней.");
	_previous.set_tooltip_text ("Предыдущая реплика в результатах поиска.");
	_view.set_tooltip_column (_columns.tooltip.index ());
	_view.signal_key_press_event ().connect (sigc::mem_fun (*this, &DubDialog::result_key), false);
	ScrolledWindow* scroll = manage (new ScrolledWindow);
	scroll->set_policy (POLICY_AUTOMATIC, POLICY_AUTOMATIC);
	scroll->set_shadow_type (SHADOW_IN);
	scroll->add (_view);
	get_vbox ()->pack_start (*scroll);

	HBox* search_bar = manage (new HBox (false, 8));
	auto query = [this, search_bar] (Entry& entry, const char* title, int width) {
		Label* label = manage (new Label (title, true));
		label->set_mnemonic_widget (entry);
		entry.set_width_chars (width);
		entry.set_tooltip_text ("Поиск без учёта регистра только в журнале. Enter — к результатам, ещё раз — перейти к реплике.");
		entry.signal_changed ().connect ([this] () { schedule_search (); });
		entry.signal_activate ().connect ([this, &entry] () {
			_enter_from = &entry;
			if (_debounce.connected ()) {
				search ();
			} else if (!_pending) {
				enter_results ();
			}
		});
		search_bar->pack_start (*label, PACK_SHRINK);
		search_bar->pack_start (entry);
	};
	query (_text_search, "_Текст", 12);
	query (_actor_search, "_Роль", 8);
	signal_key_press_event ().connect ([this] (GdkEventKey* key) {
		const auto symbol = gdk_keyval_to_lower (key->keyval);
		if ((key->state & gtk_accelerator_get_default_mod_mask ()) == GDK_CONTROL_MASK &&
		    (symbol == GDK_KEY_f || symbol == GDK_KEY_Cyrillic_a)) {
			_text_search.grab_focus ();
			_text_search.select_region (0, -1);
			return true;
		}
		return false;
	}, false);
	_clear_search.set_tooltip_text ("Очистить оба поля поиска.");
	_clear_search.signal_clicked ().connect ([this] () {
		_text_search.set_text ("");
		_actor_search.set_text ("");
		search ();
	});
	search_bar->pack_start (_clear_search, PACK_SHRINK);
	_page.set_numeric (true);
	_page.set_width_chars (3);
	_page.set_increments (1, 10);
	_page.set_tooltip_text ("В списке PgUp и PgDn перемещают на 200 результатов. Ctrl+Home и Ctrl+End — к первой и последней реплике.");
	_page.signal_value_changed ().connect ([this] () {
		if (!_refreshing && !_pending) {
			_focus = {};
			show_page (_page.get_value_as_int () - 1);
		}
	});
	search_bar->pack_start (*manage (new Label ("Стр.")), PACK_SHRINK);
	search_bar->pack_start (_page, PACK_SHRINK);
	search_bar->pack_start (_pages, PACK_SHRINK);
	_follow.set_active (true);
	_follow.set_tooltip_text ("При смене реплики под курсором показать её жирным и прокрутить журнал. Выбор для выделения диапазона остаётся отдельным.");
	_follow.signal_toggled ().connect ([this] () {
		set_weight (_active, Pango::WEIGHT_NORMAL);
		_focus = {};
		_active = SIZE_MAX;
		follow ();
	});
	search_bar->pack_start (_follow, PACK_SHRINK);
	get_vbox ()->pack_start (*search_bar, PACK_SHRINK);

	_range.set_tooltip_text ("Выделить интервал выбранной реплики. Без выбора использовать текущую или следующую реплику.");
	for (Button* button : {&_previous, &_next, &_range}) {
		get_action_area ()->pack_start (*button, PACK_SHRINK);
		get_action_area ()->set_child_secondary (*button);
	}
	add_button ("_Закрыть", RESPONSE_CLOSE);

	_scope.signal_changed ().connect ([this] () {
		if (!_refreshing && switch_scope) {
			switch_scope (_scope.get_active_row_number () == 1);
		}
	});
	auto edit = [this] () {
		if (!_refreshing) {
			changed ();
		}
	};
	_file.signal_file_set ().connect ([this] () {
		if (!_refreshing) {
			_path = _file.get_filename ();
			changed ();
		}
	});
	_discard.signal_clicked ().connect ([this] () {
		restore (nullptr);
		changed ();
	});
	_pattern.signal_changed ().connect (edit);
	_auto_match.signal_toggled ().connect (edit);
	_visible.signal_toggled ().connect (edit);
	_lane.signal_toggled ().connect (edit);
	_preroll.signal_changed ().connect (edit);
	_offset.signal_changed ().connect (edit);
	_pattern.signal_activate ().connect ([this] () { submit (false); });
	_reload.signal_clicked ().connect ([this] () { submit (false, true); });
	_apply.signal_clicked ().connect ([this] () { submit (false); });
	_remove.signal_clicked ().connect ([this] () { submit (true); });
	auto action = [this] (int op) {
		const auto row = _view.get_selection ()->get_selected ();
		jump (op, row ? _view.get_model ()->get_path (row) : TreePath ());
	};
	_previous.signal_clicked ().connect ([action] () { action (-1); });
	_next.signal_clicked ().connect ([action] () { action (1); });
	_range.signal_clicked ().connect ([action] () { action (2); });
	_view.signal_row_activated ().connect ([this] (const TreeModel::Path& path, TreeViewColumn*) { jump (0, path); });

	refresh (DubSettings (), "", "", {});
	show_all_children ();
}

DubDialog::~DubDialog ()
{
	_clock.disconnect ();
	_debounce.disconnect ();
	_scan.disconnect ();
}

void
DubDialog::on_map ()
{
	ArdourDialog::on_map ();
	if (_pending && !_scan.connected () && !_debounce.connected ()) {
		search ();
	}
	_clock = Glib::signal_timeout ().connect (sigc::mem_fun (*this, &DubDialog::follow), 50);
}

void
DubDialog::on_unmap ()
{
	cancel_export ();
	_clock.disconnect ();
	_debounce.disconnect ();
	_scan.disconnect ();
	_enter_from = nullptr;
	ArdourDialog::on_unmap ();
}

void
DubDialog::refresh (const DubSettings& state, const std::string& track_name, const std::string& id,
                    const std::vector<size_t>& indices, bool inherited, bool applied)
{
	PBD::Unwinder<bool> block (_refreshing, true);
	/* The combo may already show the incoming scope. Use the old key
	 * until its draft has been saved. A successful commit consumes it. */
	if (_has_target && !applied) {
		const auto value = settings ();
		if (edited (value)) {
			DubDraft draft {_saved, value, {}, {}};
			if (_preroll.get_text () != _saved_preroll_text) {
				draft.preroll_text = _preroll.get_text ().raw ();
			}
			if (_offset.get_text () != _saved_offset_text) {
				draft.offset_text = _offset.get_text ().raw ();
			}
			_drafts[_key] = std::move (draft);
		}
	}
	_key        = state.project ? "" : id;
	_saved      = state;
	_has_target = state.project || !id.empty ();
	_inherited  = inherited && !state.project && _has_target;
	_scope.set_active (state.project ? 1 : 0);
	if (state.project || !_has_target) {
		_track.set_text (state.project ? "По умолчанию для дорожек без своих настроек" : "");
		_track.set_tooltip_text (_track.get_text ());
	} else {
		track_renamed (track_name);
	}
	auto draft = _drafts.find (_key);
	if (_has_target && draft != _drafts.end ()) {
		restore (&draft->second);
		_drafts.erase (draft);
	} else {
		restore (nullptr);
	}
	_auto_match.set_tooltip_text (state.project ? "Для дорожек с настройками проекта при пустом фильтре искать точное совпадение роли с именем. В журнале проекта остаются все роли."
	                                           : "При пустом фильтре искать точное совпадение роли с именем дорожки. Если совпадений нет, показывать все роли.");
	_visible.set_tooltip_text (state.project ? "Влияет на дорожки с настройками проекта. Журнал и переходы останутся доступны."
	                                        : "Скрытые на таймлайне реплики остаются в журнале и доступны для переходов.");
	_file.set_sensitive (_has_target);
	_pattern.set_sensitive (_has_target);
	_visible.set_sensitive (_has_target);
	_preroll.set_sensitive (_has_target);
	_offset.set_sensitive (_has_target);
	_remove.set_sensitive (_has_target && !state.path.empty () && !_inherited);
	_remove.set_tooltip_text (state.project ? "Убрать субтитры из проекта. Файл останется на диске." : "Вернуть дорожке настройки проекта.");
	refresh_rows (indices);
}

void
DubDialog::restore (const DubDraft* draft)
{
	PBD::Unwinder<bool> block (_refreshing, true);
	const auto state = draft ? draft->restore (_saved) : _saved;
	_path = state.path;
	if (_file.get_filename ().raw () != _path) {
		_file.unselect_all ();
		if (!_path.empty ()) {
			_file.set_filename (_path);
		}
	}
	_pattern.set_text (state.pattern);
	_auto_match.set_active (state.auto_match);
	_visible.set_active (state.visible);
	_lane.set_active (state.lane);
	_preroll.set_value (state.preroll_ms / 1000.);
	_offset.set_value (state.offset_ms / 1000.);
	_saved_preroll_text = _preroll.get_text ();
	_saved_offset_text  = _offset.get_text ();
	if (draft && draft->preroll_text) {
		_preroll.set_text (*draft->preroll_text);
	}
	if (draft && draft->offset_text) {
		_offset.set_text (*draft->offset_text);
	}
}

void
DubDialog::refresh_rows (const std::vector<size_t>& indices)
{
	cancel_export ();
	/* A rename may change the saved role while a regex is being typed. */
	_columns.invalidate ();
	_book.reset (indices);
	_enter_from = nullptr;
	_focus = {};
	search ();
}

void
DubDialog::schedule_search ()
{
	_enter_from = nullptr;
	_scan.disconnect ();
	_debounce.disconnect ();
	_pending = true;
	_focus = {};
	changed ();
	_debounce = Glib::signal_timeout ().connect ([this] () {
		search ();
		return false;
	}, 140);
}

void
DubDialog::search ()
{
	_debounce.disconnect ();
	_scan.disconnect ();
	_book.search (_text_search.get_text (), _actor_search.get_text ());
	_pending = true;
	if (scan ()) {
		changed ();
		_scan = Glib::signal_idle ().connect (sigc::mem_fun (*this, &DubDialog::scan));
	}
}

bool
DubDialog::scan ()
{
	const auto deadline = g_get_monotonic_time () + 4000;
	while (_book.pending ()) {
		_book.scan (256);
		if (_book.pending () && g_get_monotonic_time () >= deadline) {
			return true;
		}
	}
	_pending = false;
	_active = SIZE_MAX;
	show_page (0);
	if (!_has_target) {
		_summary = "Выберите дорожку или переключитесь на проект.";
	} else if (_saved.path.empty ()) {
		_summary = "Выберите файл ASS, SSA или SRT.";
	} else if (!_book.scope_size ()) {
		_summary = "Нет подходящих реплик.";
	} else if (_book.ids ().empty ()) {
		_summary = "Совпадений нет. Измените поиск или нажмите «Очистить».";
	} else {
		_summary = "Найдено " + std::to_string (_book.ids ().size ()) + "   ·   В области " + std::to_string (_book.scope_size ())
		           + "   ·   Всего " + std::to_string (_rows.size ());
	}
	changed ();
	if (_focus.index != SIZE_MAX) {
		focus_cue (_focus);
	}
	enter_results ();
	return false;
}

void
DubDialog::enter_results ()
{
	/* The scan may have finished on a later idle. Do not steal focus
	 * from another field or from a newly selected track. */
	bool const requested = _enter_from && get_focus () == _enter_from;
	_enter_from = nullptr;
	if (requested && _view.get_sensitive ()) {
		_view.grab_focus ();
		browse (_book.source (0, 0));
	}
}

void
DubDialog::browse (size_t id)
{
	if (_session && id != SIZE_MAX) {
		/* Keep the selected page while the transport is parked. */
		const auto ms = std::llround (_session->transport_sample () * 1000. / _session->sample_rate ());
		focus_cue ({id, ms, 0, true});
	}
}

bool
DubDialog::result_key (GdkEventKey* key)
{
	if (_refreshing || _pending || !_view.get_sensitive ()) {
		return false;
	}
	using Move = Dubbing::CueBook::Move;
	const auto mods = key->state & gtk_accelerator_get_default_mod_mask ();
	const auto row = _view.get_selection ()->get_selected ();
	const auto path = row ? _view.get_model ()->get_path (row) : Gtk::TreePath ();
	Move move;
	if (mods == GDK_CONTROL_MASK) {
		switch (key->keyval) {
		case GDK_KEY_Home: case GDK_KEY_KP_Home: move = Move::First; break;
		case GDK_KEY_End:  case GDK_KEY_KP_End:  move = Move::Last; break;
		default: return false;
		}
	} else if (!mods) {
		switch (key->keyval) {
		case GDK_KEY_Up:        case GDK_KEY_KP_Up:        move = Move::Up; break;
		case GDK_KEY_Down:      case GDK_KEY_KP_Down:      move = Move::Down; break;
		case GDK_KEY_Page_Up:   case GDK_KEY_KP_Page_Up:   move = Move::PageUp; break;
		case GDK_KEY_Page_Down: case GDK_KEY_KP_Page_Down: move = Move::PageDown; break;
		case GDK_KEY_Return: case GDK_KEY_KP_Enter:
			jump (0, path);
			return true;
		default: return false;
		}
	} else {
		return false;
	}
	const auto id = _book.source (_current_page, path.empty () ? 0 : path[0]);
	browse (path.empty () && (move == Move::Up || move == Move::Down) ? id : _book.moved (id, move));
	return true;
}

void
DubDialog::show_page (size_t page)
{
	PBD::Unwinder<bool> block (_refreshing, true);
	_current_page = page;
	_page.set_range (_book.pages () ? 1 : 0, _book.pages ());
	_page.set_value (_book.pages () ? page + 1 : 0);
	_pages.set_text ("/ " + std::to_string (_book.pages ()));
	_view.get_selection ()->unselect_all ();
	_columns.render (_book, _rows, page, _saved.offset_ms, _active);
	if (!_book.ids ().empty ()) {
		_view.scroll_to_row (Gtk::TreePath ("0"), 0.f);
	}
}

void
DubDialog::set_weight (size_t id, int weight)
{
	const size_t pos = _book.position (id);
	if (pos != SIZE_MAX && pos / Dubbing::CueBook::page_size == _current_page) {
		_columns.set_weight (pos % Dubbing::CueBook::page_size, weight);
	}
}

bool
DubDialog::follow ()
{
	update_export ();
	if (!_session || !_follow.get_active () || _refreshing || _pending || !_view.get_sensitive ()) {
		return true;
	}
	const auto ms = static_cast<int64_t> (_session->transport_sample () * 1000.0 / _session->sample_rate ());
	const size_t id = _book.active (ms - _saved.offset_ms);
	const bool hold = _book.hold_focus (_focus, ms, _saved.offset_ms, _saved.preroll_ms, g_get_monotonic_time () / 1000);
	if (!hold) {
		_focus = {};
	}
	if (id == _active) {
		return true;
	}
	set_weight (_active, Pango::WEIGHT_NORMAL);
	_active = id;
	if (id != SIZE_MAX) {
		const auto pos = _book.position (id);
		const auto page = pos / Dubbing::CueBook::page_size;
		if (hold) {
			set_weight (id, Pango::WEIGHT_BOLD);
			return true;
		}
		if (page != _current_page) {
			show_page (page);
		} else {
			set_weight (id, Pango::WEIGHT_BOLD);
		}
		Gtk::TreePath path;
		path.push_back (pos % Dubbing::CueBook::page_size);
		_view.scroll_to_row (path);
	}
	return true;
}

void
DubDialog::track_renamed (const std::string& track_name)
{
	if (_saved.project || !_has_target) {
		return;
	}
	_track.set_text (track_name + (_inherited ? "   ·   Настройки проекта" : ""));
	_track.set_tooltip_text (_track.get_text ());
}

DubSettings
DubDialog::settings () const
{
	DubSettings state;
	state.project    = _scope.get_active_row_number () == 1;
	/* FileChooser may not resolve an embedded, moved source. Change
	 * the logical path only on an explicit file selection. */
	state.path       = _path;
	state.pattern    = _pattern.get_text ();
	state.auto_match = _auto_match.get_active ();
	state.visible    = _visible.get_active ();
	state.lane       = _lane.get_active ();
	state.preroll_ms = std::llround (_preroll.get_value () * 1000);
	state.offset_ms  = std::llround (_offset.get_value () * 1000);
	return state;
}

bool
DubDialog::edited (const DubSettings& state) const
{
	/* A spin button keeps typed text separate from its numeric adjustment
	 * until focus leaves the entry. Protect the draft even mid-keystroke. */
	return state.path != _saved.path || state.pattern != _saved.pattern ||
	       _preroll.get_text () != _saved_preroll_text || _offset.get_text () != _saved_offset_text ||
	       state.auto_match != _saved.auto_match || state.lane != _saved.lane || state.visible != _saved.visible;
}

void
DubDialog::changed ()
{
	const DubSettings state = settings ();
	const bool valid = _has_target && state.project == _saved.project && subtitle_file (state.path);
	const bool dirty = edited (state);
	const bool ready = valid && !dirty && !_pending && !_book.ids ().empty ();
	_pattern_hint.set_text (!state.project && state.auto_match ? "Пусто — по имени, затем все роли" : "Пусто — все роли");
	_auto_match.set_sensitive (_has_target && state.pattern.empty ());
	_lane.set_sensitive (_has_target && state.visible);
	_file.set_tooltip_text (state.path);
	_discard.set_sensitive (_has_target && dirty);
	_apply.set_sensitive (valid);
	_page.set_sensitive (ready && _book.pages () > 1);
	_clear_search.set_sensitive (!_text_search.get_text ().empty () || !_actor_search.get_text ().empty ());
	_reload.set_sensitive (valid && state.path == _saved.path);
	_view.set_sensitive (ready);
	_previous.set_sensitive (ready);
	_next.set_sensitive (ready);
	_range.set_sensitive (ready);
	update_export ();
	if (dirty) {
		message (valid ? "Нажмите «Применить», чтобы обновить реплики." : "Выберите файл ASS, SSA или SRT.");
	} else {
		message (_pending ? "Поиск…" : _summary);
	}
}

void
DubDialog::message (const std::string& text)
{
	_status.set_text (text);
	_status.set_tooltip_text (text);
}

void
DubDialog::submit (bool clear, bool reload)
{
	const Gtk::Button& button = clear ? _remove : (reload ? _reload : _apply);
	if (_refreshing || !apply || !button.get_sensitive ()) {
		return;
	}
	_preroll.update ();
	_offset.update ();
	DubSettings state = clear ? _saved : settings ();
	state.reload      = reload;
	apply (state, clear);
}

void
DubDialog::jump (int op, const Gtk::TreePath& path)
{
	if (_refreshing || !navigate || !_view.get_sensitive () || (op == 0 && path.empty ())) {
		return;
	}
	size_t index = SIZE_MAX;
	if (!path.empty ()) {
		index = _book.source (_current_page, path[0]);
		if (index == SIZE_MAX) {
			return;
		}
		if (op == -1 || op == 1) {
			index = _book.adjacent (index, op);
			if (index == SIZE_MAX) {
				message ("Граница списка реплик.");
				return;
			}
		}
	} else if (op == 2 && _follow.get_active ()) {
		index = _active;
	}
	navigate (op, index, _book.ids ());
}

void
DubDialog::focus_cue (const Dubbing::Cursor& cursor)
{
	_focus = cursor;
	if (_pending) {
		return;
	}
	const auto pos = _book.position (_focus.index);
	if (pos == SIZE_MAX) {
		_focus = {};
		_view.get_selection ()->unselect_all ();
		return;
	}
	const auto page = pos / Dubbing::CueBook::page_size;
	if (page != _current_page) {
		show_page (page);
	}
	Gtk::TreePath path;
	path.push_back (pos % Dubbing::CueBook::page_size);
	_view.set_cursor (path);
	_view.scroll_to_row (path);
}

bool
DubDialog::can_export () const
{
	/* View sensitivity also checks for unapplied edits, including raw
	 * spin-button input, and that the scope has a valid source. */
	return _session && Dubbing::Export::available (_book, _pending, _view.get_sensitive (), _session->actively_recording ());
}

void
DubDialog::update_export ()
{
	const bool ready = can_export ();
	if (_csv.get_sensitive () != ready) {
		_csv.set_sensitive (ready);
		_srt.set_sensitive (ready);
		if (!ready) {
			cancel_export ();
		}
	}
}

void
DubDialog::cancel_export ()
{
	if (_export) {
		_export->chooser.hide ();
		_export->confirm.hide ();
	}
}

void
DubDialog::choose_export (bool srt)
{
	if (!can_export () || _refreshing) {
		return;
	}
	if (!_export) {
		_export.reset (new ExportUI (*this));
	}
	_export->srt = srt;
	auto& dialog = _export->chooser;
	/* GTK2 resets the startup folder on unmap. Use the actual session
	 * directory as the first hint, then keep the user's local choice. */
	const auto folder = _export->folder.empty () ? _session->path () : _export->folder;
	if (g_path_is_absolute (folder.c_str ()) && g_file_test (folder.c_str (), G_FILE_TEST_IS_DIR)) {
		dialog.set_current_folder (folder);
	}
	dialog.set_title ((srt ? "Субтитры SRT" : "Лист записи CSV") + std::string (" · Реплик ") + std::to_string (_book.ids ().size ()));
	dialog.set_current_name (srt ? "Реплики.srt" : "Лист записи.csv");
	dialog.present ();
}

void
DubDialog::export_response (int response)
{
	auto& dialog = _export->chooser;
	if (!dialog.get_visible ()) {
		return;
	}
	std::string path = dialog.get_filename ();
	dialog.hide ();
	if (response != Gtk::RESPONSE_ACCEPT || path.empty () || !can_export () || _refreshing) {
		return;
	}
	if (!std::filesystem::u8path (path).has_extension ()) {
		path += _export->srt ? ".srt" : ".csv";
	}
	auto& target = _export->target;
	const auto error = Dubbing::Export::inspect (path, _saved.path, target);
	if (!error.empty ()) {
		message (error);
	} else if (_export->srt != (target.format == Dubbing::Export::Format::SRT)) {
		message (_export->srt ? "Укажите расширение .srt." : "Укажите расширение .csv.");
	} else if (target.exists) {
		_export->confirm.set_secondary_text (target.path, false);
		_export->confirm.present ();
	} else {
		write_export (false);
	}
}

void
DubDialog::write_export (bool confirmed)
{
	const auto allowed = [this] () { return !_refreshing && get_mapped () && can_export (); };
	const auto result = Dubbing::Export::save (_export->target, confirmed, _saved.path, _rows, _book.ids (),
	                                           _saved.offset_ms, _saved.preroll_ms, allowed);
	message (result.error.empty () ? "Сохранено реплик " + std::to_string (result.count) + " · " + _export->target.path : result.error);
}
