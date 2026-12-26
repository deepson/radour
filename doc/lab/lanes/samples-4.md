# HOST-04. Ошибки загрузки LV2 и редактор в отдельном процессе

База `5eab736`. Автономные тесты `7d9924b`. Дополняет [проверку обнаружения, DSP и окон](samples-3.md).

**Статус.** В ветку вошли тесты. Переход на Generic Controls проверен на отдельной копии программы. Автоматическое согласование отказало в записи четырёх исходных файлов GTK, сославшись на запрет production из прошлого этапа. В конце приведён текст изменений временной копии для ревью. Тесты ничего не подменяют в исполняемом файле DAW.

## Локальные пакеты

- Calf 0.90.9-2. В `/usr/share/calf/gui-compressor.xml` есть разметка регуляторов и индикаторов, но плагину нужен код, создающий эти виджеты. `calf.lv2/Compressor.ttl` не связывает DSP с UI. В `/usr/lib/calf/libcalf.so` найден `lv2_descriptor`, отсутствует `lv2ui_descriptor`. В списке зависимостей этой библиотеки нет GTK.
- EQ10Q 2.2-8. `eq10qs.ttl` ссылается на GtkUI с `urid:map`, однако каталога gui и его `eq10q_gui.so` нет. Ни одна из 17 библиотек в `sapistaEQv2.lv2` не экспортирует `lv2ui_descriptor`. У `eq10qs.so` зависимости libm, FFTW и libc.
- Архивы этих же версий в локальном кэше pacman также не содержат недостающих редакторов. Переустановка из них не восстановит UI. Нужна совместимая сборка Calf с пользовательским интерфейсом и соответствующими TTL, для EQ10Q понадобится библиотека UI с правильным URI дескриптора и ресурсами. Системные GTK2, LV2 и Suil дают API для хоста. Правка одного URI или установка другого модуля Suil отсутствующий код не восполнит.

Для повторной проверки без установки выполните

```sh
pacman -Q calf eq10q
pacman -Ql calf eq10q | grep -E 'gui-compressor.xml|\.so$|/gui/'
for file in /usr/lib/calf/libcalf.so /usr/lib/lv2/sapistaEQv2.lv2/*.so
do
    echo "$file"
    nm -D --defined-only "$file" | grep -E 'lv2(ui)?_descriptor'
done
for file in /var/cache/pacman/pkg/calf-0.90.9-2-x86_64.pkg.tar.zst /var/cache/pacman/pkg/eq10q-2.2-8-x86_64.pkg.tar.zst
do
    bsdtar -tf "$file" | grep -E '\.so$|/gui/'
done
```

## Автономная приёмка

Из корня worktree, с установленными зависимостями из [предыдущего этапа](samples-3.md) и `gtk+-2.0` в pkg-config. Переменная STUDIO указывает на проверяемую копию DAW Lab. Для сравнения со штатной локальной сборкой оставьте её незаданной.

```sh
tools="$(git rev-parse --path-format=absolute --git-common-dir)/../../../work"
export PATH="$tools/night-test/testtools/usr/bin:$PATH"
probe=tools/lab/distribution/test_lv2_ui.py
studio="${STUDIO:-$tools/../outputs/Studio}"
python3 -B "$probe" --studio "$studio" --lv2-path /usr/lib/lv2 --require-ui lsp --check-external
python3 -B "$probe" --studio "$studio" --lv2-path /usr/lib/lv2 --require-ui lsp --check-external --check-fallback
```

Первый режим прошёл на исходной сборке. Он допускает отсутствие окна при пропавшей библиотеке UI, чтобы проверить внешний процесс и на прежнем хосте. Второй требует Generic Controls. При включении обоих флагов стенд дополнительно обрезает созданную им временную библиотеку тестового редактора и проверяет ошибку dlopen. Без `--studio` оба флага отклоняются. Работать только с доверенными бандлами.

| Сценарий | Наблюдение |
|---|---|
| Неизменённый хост 9.8.10, строгий режим | Код 1. Для EQ10Q есть `generic-eq10q`, нет окна `vendor-eq10q` |
| Временная копия, штатные бандлы | LSP открыл собственный редактор. Оба запроса Calf и оба запроса EQ10Q открыли Generic. Для EQ10Q две видимые формы 1492×668 |
| Та же копия, нет модуля Suil для X11 | У LSP вместо собственного UI видна форма 1740×669, совпавшая с явным Generic |
| Внешний тестовый UI на копии EQ10Q | Отдельный PID GTK2, подтверждён проход +6 дБ в обе стороны, лишнего окна Generic нет |
| Усечённый внешний модуль | Ошибка file too short, показана форма Generic для EQ10Q, штатный UI LSP сохранён |

Размеры конкретного Xvfb приведены для справки. Тест требует совпадения размеров с явно открытым Generic в той же сессии, видимости, класса и роли окна. Проверяет ошибки Suil, карты библиотек тестового хоста, штатный выход Ctrl+Q. Предупреждение о недоступном MIDI-синтезаторе ожидаемо при скрытых остальных бандлах.

## Внешний процесс

[Тестовый модуль](../../../tools/lab/distribution/test_lv2_ui_external.cc) собирается в двух вариантах. Для него [стенд](../../../tools/lab/distribution/test_lv2_ui.py) копирует только eq10qs.so и eq10qs.ttl во временный бандл с собственным manifest.ttl. В этой копии редактор имеет тип `ui:external` и отдельный URI `urn:dawlab:test:external`. Настоящий DSP EQ10Q остаётся в DAW Lab. Suil загружает тестовый дескриптор в YTK, тот запускает процесс с системным GTK2. Обмен идёт через локальную пару сокетов AF_UNIX без сетевой службы.

После показа ползунок передаёт 6,0 в порт 2 `output_gain` через LV2UI_Write_Function. Рабочий процесс подтверждает значение только при обратном событии от хоста и видимом виджете. Проверяются отдельный PID и отсутствие системной GTK2 в DAW Lab. [Сценарий](../../../tools/lab/distribution/test_lv2_ui_host.py) сохраняет временную сессию перед выходом, поскольку изменение параметра помечает её изменённой. При первой проверке без сохранения выход превысил тайм-аут. После добавления Ctrl+S завершение штатное.

Это подтверждает возможность отдельного процесса для простого управления. Рабочий процесс в опыте рисует один синтетический ползунок. Полноценный хост должен загрузить настоящий GtkUI в дочернем процессе, согласовать URID, передавать события Atom и управление автоматизацией, корректно обрабатывать закрытие, зависание и перезапуск. Указатели instance-access и data-access действуют только в адресном пространстве владельца. Тестовый протокол одного float не решает эти задачи. Штатные GtkUI Calf и EQ10Q локально не проверены из-за отсутствия исполняемого кода.

## Ревью временной копии

Проверка `on_window_show` по одному возвращаемому false сломала бы рабочие внешние UI. Они владеют отдельным окном. В прототипе после завершения вызова проверяется также отсутствие экземпляра Suil. Отсутствующий виджет освобождает экземпляр, включая внешний вариант. При ошибке сохраняется ссылка на ту же вставку, неудачный редактор отделяется от контейнера и удаляется, заново используются создание GenericPluginUI, сигналы показа, скрытия и фокуса, пресеты и расчёт размеров. Переход действует до уничтожения этого окна. При нормальной загрузке выбор не меняется. Лог сохраняет причину ошибки Suil.

Обе единицы C++ проверены с `g++ -std=c++17 -fsyntax-only` по заголовкам этой ветки и готовым конфигурационным заголовкам. Для запуска создана отдельная копия с теми же изменениями поверх версии заголовков интегратора, где уже менялись заголовки окон. Временный двоичный файл скомпонован из двух новых объектов `-O0`, остальных готовых объектов GTK, библиотек установленной Studio и отдельной офлайн-сборки статической библиотеки daw-cues из своей копии. Этот результат проверяет поведение прототипа. Полная сборка Waf и проверка конечного пакета не проводились. Профили, Xvfb, сессии, Dummy и тестовый бандл изолированы. Реальный экран, устройства и пользовательские плагины не использовались.

## Текст прототипа для ревью

Ниже приведено сравнение с `5eab736` без контекстных строк. Это материал документации. Исходники GTK в ветке остались без изменения.

```diff
--- a/gtk2_ardour/plugin_ui.cc
+++ b/gtk2_ardour/plugin_ui.cc
@@ -118,0 +119 @@
+	, _scrollable (scrollable)
@@ -171,9 +172 @@
-		GenericPluginUI* pu = new GenericPluginUI (pib, scrollable);
-
-		_pluginui = pu;
-		_pluginui->KeyboardFocused.connect (sigc::mem_fun (*this, &PluginUIWindow::keyboard_focused));
-		add (*pu);
-		set_wmclass (X_("ardour_plugin_editor"), PROGRAM_NAME);
-
-		signal_map_event ().connect (sigc::mem_fun (*pu, &GenericPluginUI::start_updating));
-		signal_unmap_event ().connect (sigc::mem_fun (*pu, &GenericPluginUI::stop_updating));
+		create_generic_editor (pib);
@@ -186,0 +180,24 @@
+	set_border_width (0);
+	resize_preferred ();
+	unset_transient_for ();
+}
+
+void
+PluginUIWindow::create_generic_editor (std::shared_ptr<PlugInsertBase> pib)
+{
+	GenericPluginUI* pu = new GenericPluginUI (pib, _scrollable);
+
+	_pluginui = pu;
+	_pluginui->KeyboardFocused.connect (sigc::mem_fun (*this, &PluginUIWindow::keyboard_focused));
+	add (*pu);
+	if (!get_realized ()) {
+		set_wmclass (X_("ardour_plugin_editor"), PROGRAM_NAME);
+	}
+
+	signal_map_event ().connect (sigc::mem_fun (*pu, &GenericPluginUI::start_updating));
+	signal_unmap_event ().connect (sigc::mem_fun (*pu, &GenericPluginUI::stop_updating));
+}
+
+void
+PluginUIWindow::resize_preferred ()
+{
@@ -190,4 +207,2 @@
-	if (scrollable) {
-		if (h > 600) {
-			h = 600;
-		}
+	if (_scrollable && h > 600) {
+		h = 600;
@@ -196 +210,0 @@
-	set_border_width (0);
@@ -199 +212,0 @@
-	unset_transient_for ();
@@ -235 +248,22 @@
-		if (_pluginui->on_window_show (_title)) {
+		bool show_window = _pluginui->on_window_show (_title);
+#ifdef HAVE_SUIL
+		/* An external UI also returns false when it opened successfully.
+		 * Only replace a failed Suil instance, after its show call returns. */
+		if (!show_window) {
+			LV2PluginUI* lv2 = dynamic_cast<LV2PluginUI*> (_pluginui);
+			if (lv2 && !lv2->instantiated ()) {
+				auto pib = lv2->insert ();
+				warning << string_compose (_("Cannot open the LV2 editor for %1. Using generic controls."), pib->plugin ()->name ()) << endmsg;
+				remove ();
+				_pluginui = nullptr;
+				delete lv2;
+				_keyboard_focused = false;
+				create_generic_editor (pib);
+				resize_preferred ();
+				_pluginui->update_preset_list ();
+				_pluginui->update_preset ();
+				show_window = _pluginui->on_window_show (_title);
+			}
+		}
+#endif
+		if (show_window) {
--- a/gtk2_ardour/plugin_ui.h
+++ b/gtk2_ardour/plugin_ui.h
@@ -385,0 +386 @@
+	bool const _scrollable;
@@ -390,0 +392 @@
+	void create_generic_editor (std::shared_ptr<ARDOUR::PlugInsertBase>);
--- a/gtk2_ardour/lv2_plugin_ui.cc
+++ b/gtk2_ardour/lv2_plugin_ui.cc
@@ -349,0 +350 @@
+		_external_title                   = title;
@@ -351 +352 @@
-		_external_ui_host.plugin_human_id = strdup(title.c_str());
+		_external_ui_host.plugin_human_id = _external_title.c_str ();
@@ -432,2 +432,0 @@
-#define GET_WIDGET(inst) suil_instance_get_widget((SuilInstance*)inst);
-
@@ -434,0 +434,7 @@
+	SuilWidget widget = suil_instance_get_widget ((SuilInstance*)_inst);
+	if (!widget) {
+		error << _("failed to get LV2 UI widget") << endmsg;
+		suil_instance_free ((SuilInstance*)_inst);
+		_inst = NULL;
+		return;
+	}
@@ -436,7 +442 @@
-		GtkWidget* c_widget = (GtkWidget*)GET_WIDGET(_inst);
-		if (!c_widget) {
-			error << _("failed to get LV2 UI widget") << endmsg;
-			suil_instance_free((SuilInstance*)_inst);
-			_inst = NULL;
-			return;
-		}
+		GtkWidget* c_widget = (GtkWidget*)widget;
@@ -451 +451 @@
-		_external_ui_ptr = (struct lv2_external_ui*)GET_WIDGET(_inst);
+		_external_ui_ptr = (struct lv2_external_ui*)widget;
@@ -492 +492 @@
-		GtkWidget* c_widget = (GtkWidget*)GET_WIDGET(_inst);
+		GtkWidget* c_widget = (GtkWidget*)suil_instance_get_widget ((SuilInstance*)_inst);
--- a/gtk2_ardour/lv2_plugin_ui.h
+++ b/gtk2_ardour/lv2_plugin_ui.h
@@ -71,0 +72,3 @@
+	bool instantiated () const { return _inst != nullptr; }
+	std::shared_ptr<ARDOUR::PlugInsertBase> insert () const { return _pib; }
+
@@ -90,0 +94 @@
+	std::string                               _external_title;
```
