/* SPDX-License-Identifier: GPL-3.0-or-later */
#include <ytkmm/checkbutton.h>
#include <ytkmm/comboboxtext.h>
#include <ytkmm/spinbutton.h>
#include <ytkmm/table.h>

#include "ardour_dialog.h"
#include "ardour_message.h"
#include "audio_time_axis.h"
#include "automation_time_axis.h"
#include "dub_gain.h"
#include "editor.h"
#include "editor_drag.h"
#include "selection.h"
#include "temporal/tempo.h"

#include "pbd/i18n.h"

namespace {

using Dubbing::GainBatch;
using Dubbing::GainSettings;

bool
configure (GainSettings& settings, bool& fader)
{
	using namespace Gtk;
	ArdourDialog dialog (_("Громкость выделения"), true);
	Table form (5, 2, false);
	ComboBoxText target;
	SpinButton db, attack, release;
	CheckButton unity (_("Вернуть громкость внутри выделения к _0 дБ"), true);
	Button defaults (_("Сбросить _параметры"), true);
	Label hint;
	dialog.get_vbox ()->set_spacing (10);
	dialog.get_vbox ()->set_border_width (10);
	form.set_row_spacings (6);
	form.set_col_spacings (14);
	auto field = [&] (int row, char const* title, Widget& widget) {
		auto* label = manage (new Label (title, ALIGN_LEFT, ALIGN_CENTER, true));
		label->set_mnemonic_widget (widget);
		form.attach (*label, 0, 1, row, row + 1, FILL, FILL);
		form.attach (widget, 1, 2, row, row + 1, FILL | EXPAND, FILL);
	};
	target.append (_("Огибающие регионов"));
	target.append (_("Автоматизация фейдера дорожки"));
	auto explain = [&] {
		hint.set_text (target.get_active_row_number () == 1
		               ? _("Фейдер действует на все слои, включая заблокированные регионы.\nДля ручного фейдера включится чтение автоматизации.")
		               : _("Огибающая перемещается вместе с регионом.\nПереходы остаются внутри выделения и не прерываются на стыках."));
	};
	target.signal_changed ().connect (explain);
	target.set_active (fader ? 1 : 0);
	hint.set_alignment (ALIGN_LEFT, ALIGN_CENTER);
	for (auto* spin : {&db, &attack, &release}) {
		spin->set_numeric (true);
		spin->set_digits (1);
		spin->set_increments (0.1, spin == &db ? 1. : 10.);
		spin->set_range (spin == &db ? -60. : 0., spin == &db ? 60. : 5000.);
		spin->set_activates_default ();
	}
	auto fill = [&] (GainSettings const& s) {
		db.set_value (s.db);
		attack.set_value (s.attack_ms);
		release.set_value (s.release_ms);
		unity.set_active (false);
	};
	unity.signal_toggled ().connect ([&] { db.set_sensitive (!unity.get_active ()); });
	defaults.signal_clicked ().connect ([&] { fill (GainSettings {}); });
	fill (settings);
	field (0, _("Изменить"), target);
	field (1, _("_Усиление, дБ"), db);
	field (2, _("Переход в _начале, мс"), attack);
	field (3, _("Переход в _конце, мс"), release);
	form.attach (unity, 0, 2, 4, 5, FILL, FILL);
	dialog.get_vbox ()->pack_start (form, PACK_SHRINK);
	dialog.get_vbox ()->pack_start (hint, PACK_SHRINK);
	dialog.get_vbox ()->pack_start (defaults, PACK_SHRINK);
	dialog.add_button (_("Отмена"), RESPONSE_CANCEL);
	dialog.add_button (_("Применить"), RESPONSE_ACCEPT);
	dialog.set_default_response (RESPONSE_ACCEPT);
	dialog.show_all ();
	db.grab_focus ();
	db.select_region (0, -1);
	if (dialog.run () != RESPONSE_ACCEPT) {
		return false;
	}
	db.update ();
	attack.update ();
	release.update ();
	settings = {db.get_value (), attack.get_value (), release.get_value (), unity.get_active ()};
	fader = target.get_active_row_number () == 1;
	return settings.reset || settings.db != 0.;
}

} // namespace

void
Editor::dub_adjust_gain (int step)
{
	auto* const session = _session;
	auto can_edit = [&] {
		return session && _session == session && session->writable () && !session->actively_recording () &&
		       !session->deletion_in_progress () && !session->current_reversible_command () && !_drags->active () &&
		       !(lock_dialog && lock_dialog->get_visible ());
	};
	if (!can_edit ()) {
		return;
	}
	auto ranges = [&] {
		std::vector<GainBatch::Range> result;
		for (auto const& r : selection->time) {
			result.emplace_back (r.start ().samples (), r.end ().samples ());
		}
		return result;
	};
	auto tracks = [&] {
		std::map<GainBatch::Track, std::shared_ptr<ARDOUR::Playlist>> result;
		for (auto* view : selection->tracks) {
			GainBatch::Track track;
			if (auto* audio = dynamic_cast<AudioTimeAxisView*> (view)) {
				track = audio->audio_track ();
			} else if (auto* lane = dynamic_cast<AutomationTimeAxisView*> (view)) {
				track = std::dynamic_pointer_cast<ARDOUR::AudioTrack> (lane->parent_stripable ());
				if (track && lane->control () != track->gain_control ()) {
					continue;
				}
			}
			if (track) {
				result.emplace (track, track->freeze_state () == ARDOUR::Track::Frozen ? nullptr : track->playlist ());
			}
		}
		return result;
	};

	auto const tempo = Temporal::TempoMap::use ();
	auto const spans = ranges ();
	auto const selected = tracks ();
	if (spans.empty () || selected.empty ()) {
		ArdourMessageDialog (_("Выделите фразу по времени на незамороженной аудиодорожке или на полосе её фейдера.")).run ();
		return;
	}
	auto unchanged = [&] {
		return can_edit () && tempo == Temporal::TempoMap::use () && spans == ranges () && selected == tracks ();
	};
	/* Keep the original +/-1 dB shortcuts independent of the dialog. */
	static GainSettings previous;
	GainSettings settings {double (step)};
	bool fader = std::all_of (selection->tracks.begin (), selection->tracks.end (),
	                          [] (auto* view) { return dynamic_cast<AutomationTimeAxisView*> (view) != nullptr; });
	if (!step) {
		settings = previous;
		if (!configure (settings, fader) || !unchanged ()) {
			return;
		}
	}

	GainBatch batch (spans, session->sample_rate (), settings);
	if (!batch.has_ranges ()) {
		ArdourMessageDialog (_("Для плавного изменения громкости выделите хотя бы два отсчёта.")).run ();
		return;
	}
	for (auto const& item : selected) {
		if (!item.second) {
			++batch.skipped;
		} else if (fader) {
			batch.collect_fader (item.first);
		} else {
			batch.collect (item.second);
		}
	}

	if (!batch.size ()) {
		ArdourMessageDialog (batch.limited ? _("Достигнут верхний предел громкости.")
		                     : fader ? _("Нет изменений. Проверьте длительность выделения, заморозку, режим фейдера, отключённые кривые и управление VCA.")
		                             : _("Нет изменений. Проверьте выделение, заморозку, блокировку и отключённые огибающие.")).run ();
		return;
	}
	if (batch.layers || batch.skipped || batch.limited) {
		std::string message;
		if (batch.layers) {
			message += _("В выделении есть наложения или заглушённые регионы. Изменятся все доступные слои, в том числе неслышимые дубли.\n\n");
		}
		if (batch.skipped) {
			message += fader ? _("Пропущены недоступные фейдеры или слишком короткие интервалы в долях.\n\n")
			                 : _("Пропущены замороженные дорожки, заблокированные регионы или недоступные огибающие.\n\n");
		}
		if (batch.limited) {
			message += _("Часть точек достигнет верхнего предела громкости.\n\n");
		}
		message += string_compose (fader ? _("Будет изменено фейдеров — %1.") : _("Будет изменено регионов — %1."), batch.size ());
		ArdourMessageDialog confirm (message, false, Gtk::MESSAGE_WARNING, Gtk::BUTTONS_NONE, true);
		confirm.add_button (_("Отмена"), Gtk::RESPONSE_CANCEL);
		confirm.add_button (batch.layers ? _("Изменить все доступные слои") : _("Применить"), Gtk::RESPONSE_ACCEPT);
		confirm.set_default_response (Gtk::RESPONSE_CANCEL);
		if (confirm.run () != Gtk::RESPONSE_ACCEPT || !unchanged () || !batch.current ()) {
			return;
		}
	}

	if (!can_edit ()) {
		return;
	}
	ARDOUR::Session::StateProtector guard (session);
	if (guard.save_in_progress ()) {
		return;
	}
	begin_reversible_command (fader ? _("Громкость выделения на фейдере") : _("Громкость выделения в регионах"));
	batch.apply (*session);
	commit_reversible_command ();
	session->set_dirty ();
	if (!step) {
		previous = settings;
	}
}
