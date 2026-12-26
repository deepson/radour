// SPDX-License-Identifier: GPL-3.0-or-later
#include "lab_plugin_dialog.h"
#include "lab_plugin_policy.h"
#include "lab_installer.h"
#include "lab_scan_windows.h"

#include <array>

#include <glibmm/convert.h>
#include <ydk/gdkkeysyms.h>
#include <ytkmm/box.h>
#include <ytkmm/checkbutton.h>
#include <ytkmm/comboboxtext.h>
#include <ytkmm/entry.h>
#include <ytkmm/filechooserdialog.h>
#include <ytkmm/label.h>
#include <ytkmm/messagedialog.h>
#include <ytkmm/table.h>

namespace DAWLab {
namespace {

using Policy = PluginPolicy;
using Host = Policy::Host;
using Result = Policy::Result;

enum Field { Native, Wine, Prefix, DXVK, VKD3D, Count };

bool
save_shortcut (const GdkEventKey& event)
{
	const auto modifiers = GDK_CONTROL_MASK | GDK_SHIFT_MASK | GDK_MOD1_MASK | GDK_SUPER_MASK;
	return (event.state & modifiers) == GDK_CONTROL_MASK && (event.keyval == GDK_Return || event.keyval == GDK_KP_Enter);
}

struct Draft {
	Policy::Settings values;
	std::array<bool, Count> inherit {};
};

struct Editor {
	explicit Editor (const Policy::Key& k) : key (k) {}

	const Policy::Key key;
	Policy policy;

	bool global () const { return key.first.empty () && key.second.empty (); }
	bool windows () const { return key.first == "Windows_VST" || key.first == "Windows_VST3"; }

	Result load ()
	{
		if (!global () && Policy::validate (key) != Result::Ok) {
			return Result::InvalidKey;
		}
		return policy.load ();
	}

	Draft read (bool reset = false) const
	{
		Draft draft;
		if (global ()) {
			if (!reset) {
				draft.values = policy.defaults ();
			}
		} else if (reset) {
			draft.values = policy.defaults ();
			draft.inherit.fill (true);
		} else {
			const auto o = policy.get_override (key);
			draft.values = policy.effective (key);
			draft.inherit = { !o.host, !o.wine, !o.prefix, !o.dxvk, !o.vkd3d };
		}
		return draft;
	}

	// Probe only new explicit choices, never run the binary or initialize a prefix.
	std::string path_warning (const Draft& draft) const
	{
		const auto& v = draft.values;
		if (Policy::validate (v) != Result::Ok) {
			return {}; // save() will report the syntax error
		}
		auto old = read ();
		std::string warning;
		if (!draft.inherit[Wine] && !v.wine.empty () && (old.inherit[Wine] || old.values.wine != v.wine) &&
		    (!g_file_test (v.wine.c_str (), G_FILE_TEST_IS_REGULAR) || !g_file_test (v.wine.c_str (), G_FILE_TEST_IS_EXECUTABLE))) {
			warning += "По пути Wine не найден исполняемый файл.\n";
		}
		if (!draft.inherit[Prefix] && !v.prefix.empty () && (old.inherit[Prefix] || old.values.prefix != v.prefix) &&
		    !g_file_test (v.prefix.c_str (), G_FILE_TEST_IS_DIR)) {
			warning += "Папка префикса не найдена.\n";
		}
		return warning;
	}

	Result save (const Draft& draft) const
	{
		// Keep the loaded revision and defaults intact on validation or I/O errors.
		auto next = policy;
		const auto& v = draft.values;
		Result result;
		if (global ()) {
			result = next.set_defaults (v);
		} else {
			Policy::Override o;
			if (!draft.inherit[Native]) o.host = v.host;
			if (!draft.inherit[Wine])   o.wine = v.wine;
			if (!draft.inherit[Prefix]) o.prefix = v.prefix;
			if (!draft.inherit[DXVK])   o.dxvk = v.dxvk;
			if (!draft.inherit[VKD3D])  o.vkd3d = v.vkd3d;
			result = next.set_override (key, o);
		}
		return result == Result::Ok ? next.save () : result;
	}
};

const char*
message (Result status)
{
	switch (status) {
	case Result::InvalidKey:         return "Нужны поддерживаемый формат и идентификатор плагина.";
	case Result::InvalidHost:        return "Выберите режим запуска нативного плагина.";
	case Result::InvalidWine:        return "Укажите абсолютный путь к файлу Wine без аргументов или очистите поле. Исключите «..», «.» и пустые части пути.";
	case Result::InvalidPrefix:      return "Укажите абсолютный путь к отдельной папке префикса без «..», «.» и завершающего «/» или очистите поле.";
	case Result::InvalidProfile:     return "Проверьте каталог настроек DAW Lab и права доступа.";
	case Result::InvalidFile:        return "Файл настроек повреждён или небезопасен.";
	case Result::UnsupportedVersion: return "Версия файла настроек не поддерживается.";
	case Result::LimitExceeded:      return "Превышен допустимый размер данных настроек.";
	case Result::Busy:               return "Файл настроек занят. Повторите сохранение позже.";
	case Result::Conflict:           return "Настройки изменились в другом окне. Загружены новые значения. Проверьте их перед сохранением.";
	case Result::DurabilityUnknown:  return "Файл обновлён, но подтвердить запись на диск не удалось. Проверьте настройки после открытия.";
	case Result::IoError:            return "Ошибка доступа к локальному файлу настроек. Проверьте права и свободное место.";
	default:                         return Policy::name (status);
	}
}

void
alert (Gtk::Window& parent, const std::string& text, Gtk::MessageType type = Gtk::MESSAGE_ERROR)
{
	Gtk::MessageDialog box (parent, text, false, type, Gtk::BUTTONS_OK, true);
	box.run ();
}

class PathField : public Gtk::HBox
{
public:
	Gtk::Entry entry;

	PathField (Gtk::Window& parent, bool folder)
		: Gtk::HBox (false, 4)
	{
		entry.set_width_chars (28);
		entry.set_activates_default ();
		pack_start (entry);
		auto* browse = Gtk::manage (new Gtk::Button ("Обзор…"));
		auto* clear = Gtk::manage (new Gtk::Button ("Очистить"));
		pack_start (*browse, Gtk::PACK_SHRINK);
		pack_start (*clear, Gtk::PACK_SHRINK);
		clear->signal_clicked ().connect ([this] {
			entry.set_text ("");
			entry.grab_focus ();
		});
		browse->signal_clicked ().connect ([this, &parent, folder] {
			Gtk::FileChooserDialog picker (parent, folder ? "Папка префикса Wine" : "Исполняемый файл Wine",
			                               folder ? Gtk::FILE_CHOOSER_ACTION_SELECT_FOLDER : Gtk::FILE_CHOOSER_ACTION_OPEN);
			picker.set_local_only (true);
			picker.set_create_folders (false);
			picker.add_button ("_Отмена", Gtk::RESPONSE_CANCEL);
			picker.add_button ("_Выбрать", Gtk::RESPONSE_OK);
			picker.set_default_response (Gtk::RESPONSE_OK);
			if (picker.run () == Gtk::RESPONSE_OK) {
				try {
					entry.set_text (Glib::filename_to_utf8 (picker.get_filename ()));
				} catch (const Glib::ConvertError&) {
					alert (picker, "Не удалось преобразовать путь в UTF-8.");
				}
			}
		});
	}
};

class PluginDialog : public Gtk::Dialog
{
	Editor& editor;
	Gtk::Table table { Count, 3 };
	Gtk::ComboBoxText host;
	PathField wine { *this, false };
	PathField prefix { *this, true };
	Gtk::CheckButton dxvk { "Включить" };
	Gtk::CheckButton vkd3d { "Включить" };
	std::array<Gtk::CheckButton, Count> inherit;

	void note (const std::string& text, bool ellipsize = false)
	{
		auto* label = Gtk::manage (new Gtk::Label ());
		label->set_alignment (0, 0.5);
		label->set_text (text);
		if (ellipsize) {
			label->set_single_line_mode ();
			label->set_ellipsize (Pango::ELLIPSIZE_MIDDLE);
			label->set_tooltip_text (text);
		} else {
			// GTK2 computes the height of wrapped labels before final layout.
			// The fixed explanatory lines below fit without truncation.
			label->set_selectable (false);
		}
		get_vbox ()->pack_start (*label, Gtk::PACK_SHRINK);
	}

	void field (Field i, const char* title, Gtk::Widget& widget, Gtk::Widget& focus)
	{
		auto* label = Gtk::manage (new Gtk::Label ());
		label->set_text_with_mnemonic (title);
		label->set_mnemonic_widget (focus);
		label->set_alignment (0, 0.5);
		table.attach (*label, 0, 1, i, i + 1, Gtk::FILL, Gtk::SHRINK);
		table.attach (widget, 1, 2, i, i + 1, Gtk::EXPAND | Gtk::FILL, Gtk::SHRINK);
		if (!editor.global ()) {
			auto& check = inherit[i];
			check.set_label ("Из общих");
			table.attach (check, 2, 3, i, i + 1, Gtk::FILL, Gtk::SHRINK);
			check.signal_toggled ().connect ([this, i, &widget] {
				bool use_default = inherit[i].get_active ();
				widget.set_sensitive (!use_default);
				if (use_default) {
					display (i, editor.policy.defaults ());
				}
			});
		}
	}

	void display (Field i, const Policy::Settings& v)
	{
		switch (i) {
		case Native: host.set_active (v.host == Host::Auto ? 0 : v.host == Host::InProcess ? 1 : 2); break;
		case Wine:   wine.entry.set_text (v.wine); break;
		case Prefix: prefix.entry.set_text (v.prefix); break;
		case DXVK:   dxvk.set_active (v.dxvk); break;
		case VKD3D:  vkd3d.set_active (v.vkd3d); break;
		case Count:  break;
		}
	}

	void populate (bool reset = false)
	{
		auto draft = editor.read (reset);
		for (Field i : { Native, Wine, Prefix, DXVK, VKD3D }) {
			inherit[i].set_active (draft.inherit[i]);
			display (i, draft.values);
		}
	}

	Draft collect () const
	{
		Draft draft;
		for (size_t i = 0; i < Count; ++i) {
			draft.inherit[i] = inherit[i].get_active ();
		}
		auto& v = draft.values;
		int row = host.get_active_row_number ();
		v.host = row == 2 ? Host::Bridge : row == 1 ? Host::InProcess : Host::Auto;
		v.wine = wine.entry.get_text ().raw ();
		v.prefix = prefix.entry.get_text ().raw ();
		v.dxvk = dxvk.get_active ();
		v.vkd3d = vkd3d.get_active ();
		return draft;
	}

	bool on_key_press_event (GdkEventKey* event) override
	{
		if (save_shortcut (*event)) {
			response (Gtk::RESPONSE_OK);
			return true;
		}
		return Gtk::Dialog::on_key_press_event (event);
	}

public:
	PluginDialog (Gtk::Window& parent, Editor& e, const std::string& label)
		: Gtk::Dialog ("Запуск плагинов", parent, true)
		, editor (e)
	{
		get_vbox ()->set_border_width (12);
		get_vbox ()->set_spacing (10);
		if (e.global ()) {
			note ("Общие настройки • Индивидуальные значения плагинов сохраняются.");
		} else {
			if (!label.empty () && g_utf8_validate (label.c_str (), label.size (), nullptr)) {
				note (label, true);
			}
			note (e.key.first + "  /  " + e.key.second, true);
			note ("Снимите «Из общих», чтобы изменить значение.");
		}
		note ("Windows-плагины работают через мост.\n"
		      "Мост для нативных плагинов в разработке.\n"
		      "Смена настроек не перезапускает плагины.");

		host.append_text ("По умолчанию (в DAW Lab)");
		host.append_text ("В DAW Lab");
		host.append_text ("В отдельном процессе (мост недоступен)");
		table.set_row_spacings (8);
		table.set_col_spacings (10);
		if (e.windows ()) {
			auto* fixed = Gtk::manage (new Gtk::Label ("Windows • Только через мост"));
			fixed->set_alignment (0, 0.5);
			table.attach (*fixed, 0, 3, Native, Native + 1, Gtk::FILL, Gtk::SHRINK);
		} else {
			field (Native, "_Нативный хост", host, host);
		}
		field (Wine, "_Wine или Proton", wine, wine.entry);
		field (Prefix, "_Префикс", prefix, prefix.entry);
		field (DXVK, "_DXVK", dxvk, dxvk);
		field (VKD3D, "_VKD3D-Proton", vkd3d, vkd3d);
		get_vbox ()->pack_start (table, Gtk::PACK_SHRINK);
		note ("Пустые пути выбирают Wine из комплекта и префикс DAW Lab.\n"
		      "Графические библиотеки ставятся только в новый префикс.\n"
		      "Перед установкой и поиском VST сохраните настройки и откройте окно снова.");

		auto* install = Gtk::manage (new Gtk::Button ("Установить из _EXE…", true));
		install->set_tooltip_text ("Используются сохранённые настройки Wine или Proton и префикса. В следующем окне можно изменить их для одного запуска.");
		install->signal_clicked ().connect ([this] {
			show_installer (*this, editor.key.first, editor.key.second);
		});
		auto* scan = Gtk::manage (new Gtk::Button ("Поиск V_ST…", true));
		scan->set_tooltip_text ("Проверить сохранённый префикс Windows, создать обёртки и получить пути для сканирования.");
		scan->signal_clicked ().connect ([this] {
			show_scan_windows (*this, editor.key.first, editor.key.second);
		});
		auto* timing = Gtk::manage (new Gtk::Button ("Проверка _RT…", true));
		timing->set_tooltip_text ("Посмотреть размер блока, время на обработку и доступные приоритеты потоков.");
		timing->signal_clicked ().connect ([this] { show_current_rt_inspector (*this); });
		auto* tools = Gtk::manage (new Gtk::HBox (false, 6));
		tools->pack_start (*install);
		tools->pack_start (*scan);
		if (e.global ()) {
			auto* pair = Gtk::manage (new Gtk::Button ("Два _префикса…", true));
			pair->set_tooltip_text ("Проверить два профиля VST2 с общим Wine и открыть отдельный экземпляр DAW Lab.");
			pair->signal_clicked ().connect ([this] { show_pair_windows (*this); });
			tools->pack_start (*pair);
		}
		tools->pack_start (*timing);
		get_vbox ()->pack_start (*tools, Gtk::PACK_SHRINK);

		auto* reset = Gtk::manage (new Gtk::Button (e.global () ? "С_бросить общие" : "С_бросить к общим", true));
		reset->signal_clicked ().connect ([this] { populate (true); });
		get_action_area ()->pack_start (*reset, Gtk::PACK_SHRINK);
		get_action_area ()->set_child_secondary (*reset);
		add_button ("_Отмена", Gtk::RESPONSE_CANCEL);
		add_button ("_Сохранить", Gtk::RESPONSE_OK)->set_tooltip_text ("Ctrl+Enter");
		set_default_response (Gtk::RESPONSE_OK);
		populate ();
		show_all_children ();
	}

	void edit ()
	{
		while (run () == Gtk::RESPONSE_OK) {
			auto draft = collect ();
			auto warning = editor.path_warning (draft);
			if (!warning.empty ()) {
				Gtk::MessageDialog confirm (*this, warning + "Всё равно сохранить пути?", false,
				                            Gtk::MESSAGE_WARNING, Gtk::BUTTONS_NONE, true);
				confirm.add_button ("_Вернуться", Gtk::RESPONSE_CANCEL);
				confirm.add_button ("_Сохранить", Gtk::RESPONSE_OK);
				confirm.set_default_response (Gtk::RESPONSE_CANCEL);
				if (confirm.run () != Gtk::RESPONSE_OK) {
					continue;
				}
			}
			Result result = editor.save (draft);
			if (result == Result::Ok) {
				return;
			}
			if (result == Result::DurabilityUnknown) {
				alert (*this, message (result), Gtk::MESSAGE_WARNING);
				return;
			}
			if (result == Result::Conflict) {
				Result reload = editor.load ();
				if (reload != Result::Ok) {
					alert (*this, message (reload));
					return;
				}
				populate ();
			}
			alert (*this, message (result));
			if (result == Result::InvalidWine) wine.entry.grab_focus ();
			if (result == Result::InvalidPrefix) prefix.entry.grab_focus ();
		}
	}
};

} // namespace

void
show_plugin_dialog (Gtk::Window& parent, const std::string& format, const std::string& id, const std::string& label)
{
	Editor editor ({ format, id });
	Result status = editor.load ();
	if (status != Result::Ok) {
		alert (parent, message (status));
		return;
	}
	PluginDialog dialog (parent, editor, label);
	dialog.edit ();
}

} // namespace DAWLab
