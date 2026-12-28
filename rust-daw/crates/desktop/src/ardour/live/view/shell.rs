// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;

const MENUS: [&str; 8] = [
    "Сессия",
    "Транспорт",
    "Правка",
    "Область",
    "Дорожка",
    "Вид",
    "Окна",
    "Справка",
];
impl Live {
    fn session_status(&self, editor: bool) -> Stateful<Div> {
        let warn = self.failed || self.offline;
        let message: SharedString = if editor
            && !warn
            && let Some(probe) = self.waves.probe()
        {
            probe.label()
        } else {
            self.status.clone()
        }
        .into();
        label(message.clone(), if warn { GOLD } else { MUTED })
            .truncate()
            .min_w_0()
            .flex_1()
            .px_1()
            .id("status-line")
            .tooltip(move |_, app| app.new(|_| icons::Hint(message.clone())).into())
    }
    pub(super) fn reset_modal(&mut self) {
        self.modal_shift = Point::default();
        self.modal_grab = None;
    }
    // The scrim occludes the root hitbox. Follow the grab across the whole
    // window, including fast motion outside the caption or across buttons.
    fn dialog_motion(&self, cx: &Context<Self>) -> impl IntoElement {
        let handle = cx.listener(|v, e: &MouseMoveEvent, _, cx| {
            if let Some((origin, start, bounds)) = v.modal_grab {
                if e.dragging() {
                    let shift = e.position - origin;
                    v.modal_shift = start
                        + point(
                            shift.x.clamp(
                                -bounds.left(),
                                (px(v.dimensions.0) - bounds.right()).max(-bounds.left()),
                            ),
                            shift.y.clamp(
                                -bounds.top(),
                                (px(v.dimensions.1) - bounds.bottom()).max(-bounds.top()),
                            ),
                        );
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                v.modal_grab = None;
            }
        });
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                w.on_mouse_event(move |e: &MouseMoveEvent, phase, w, cx| {
                    if phase == DispatchPhase::Capture {
                        handle(e, w, cx);
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }
    // Capture only the painted title. Buttons and content keep their own events.
    pub(super) fn dialog_caption(&self, cx: &Context<Self>, title: impl Into<SharedString>) -> Div {
        let bounds = std::rc::Rc::new(std::cell::Cell::new(None));
        let measured = bounds.clone();
        pack()
            .flex_1()
            .min_w_0()
            .h_full()
            .cursor_move()
            .on_children_prepainted(move |items, _, _| measured.set(items.first().copied()))
            .child(
                pack()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .gap(px(7.))
                    .when_some(dialog_style::current(), |b, c| {
                        b.child(
                            div()
                                .flex_none()
                                .w(px(2.))
                                .h(px(13.))
                                .rounded(px(1.))
                                .bg(rgb(c.accent)),
                        )
                    })
                    .child(self.dialog_motion(cx))
                    .child(label(title, INK).truncate().font_weight(FontWeight::MEDIUM)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count == 2 {
                        v.reset_modal();
                    } else if let Some(rect) = bounds.get() {
                        v.modal_grab = Some((e.position, v.modal_shift, rect));
                    }
                    cx.notify();
                }),
            )
    }
    pub(super) fn dialog_close(&self, cx: &Context<Self>, close: fn(&mut Self)) -> Stateful<Div> {
        label("×", INK)
            .id("dialog-close")
            .text_size(px(17.))
            .text_center()
            .line_height(px(20.))
            .w(px(24.))
            .h(px(21.))
            .rounded(px(4.))
            .cursor_pointer()
            .flex_none()
            .hover(|b| b.bg(rgb(0xb13954)).text_color(rgb(0xffffff)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.reset_modal();
                close(v);
                cx.stop_propagation();
                cx.notify()
            }))
    }
    pub(super) fn dialog_title(
        &self,
        cx: &Context<Self>,
        title: &'static str,
        close: fn(&mut Self),
    ) -> Div {
        pack()
            .absolute()
            .left(px(-1.))
            .right(px(-1.))
            .top(px(-27.))
            .h(px(27.))
            .pl_2()
            .pr_1()
            .bg(dialog_style::panel(0x30353a))
            .border_1()
            .border_color(dialog_style::edge(0x191b1d))
            .rounded_t(px(7.))
            .child(self.dialog_caption(cx, title))
            .child(self.dialog_close(cx, close))
    }
    // A centred dialog must remain usable after a tab change or a window resize.
    pub(super) fn dialog_offset(
        &self,
        width: f32,
        height: f32,
        external_title: bool,
    ) -> Point<Pixels> {
        let dx = px(((self.dimensions.0 - width) * 0.5).max(0.));
        let dy = px(((self.dimensions.1 - height) * 0.5).max(0.));
        let bar = if external_title { px(27.) } else { px(0.) };
        point(
            self.modal_shift.x.clamp(-dx, dx),
            self.modal_shift.y.clamp((bar - dy).min(dy), dy),
        )
    }
    fn chrome(&self, cx: &Context<Self>, width: f32) -> Div {
        let session = self.state.as_ref().map_or_else(
            || "Radour".to_string(),
            |s| {
                format!(
                    "{}{}  –  Radour",
                    if s.snap.session.dirty { "• " } else { "" },
                    if s.active_version() == s.model.name {
                        s.model.name.clone()
                    } else {
                        format!("{}  [{}]", s.model.name, s.active_version())
                    }
                )
            },
        );
        let expanded = self.expanded_header;
        let caption = label(session, 0xf4f4f4)
            .h_full()
            .flex_1()
            .min_w_0()
            .text_center()
            .pt(px(4.))
            .truncate()
            .on_mouse_down(MouseButton::Left, |e, w, _| {
                if e.click_count == 2 {
                    w.zoom_window()
                } else {
                    w.start_window_move()
                }
            });
        let controls = pack()
            .flex_none()
            .when(self.offline, |b| {
                b.child(tool(
                    cx,
                    "retry",
                    crate::tr("Подключить JACK"),
                    true,
                    |v, _, _| {
                        v.send(Action::Restart);
                        v.status = crate::tr("Подключаю JACK…").into();
                    },
                ))
            })
            .child(
                tool(cx, "min", "—", false, |_, w, _| w.minimize_window())
                    .w(px(24.))
                    .bg(rgb(0x30353a))
                    .border_0(),
            )
            .child(
                tool(cx, "max", "◇", false, |_, w, _| w.zoom_window())
                    .w(px(24.))
                    .bg(rgb(0x30353a))
                    .border_0(),
            )
            .child(
                tool(cx, "close", "×", false, |v, w, _| {
                    if v.close() {
                        w.remove_window()
                    }
                })
                .text_size(px(17.))
                .bg(rgb(0x30353a))
                .border_0()
                .w(px(26.)),
            );
        let mut frame = stack().flex_none();
        let mut menu = pack()
            .h(px(if expanded { 21. } else { 28. }))
            .gap_0()
            .pl(px(3.))
            .pr_1()
            .bg(rgb(BAR))
            .border_b_1()
            .border_color(rgb(0x202020));
        // Use the actual shaped text and device-rounded positions of the menu bar.
        let painted = self.menus.bounds.clone();
        menu = menu.on_children_prepainted(move |items, _, _| *painted.borrow_mut() = items);
        for (&i, name) in menus::BAR_ORDER.iter().zip(MENUS.map(crate::tr)) {
            menu = menu.child(
                label(name, INK)
                    .id(("menu", i))
                    .px(px(1.))
                    .flex()
                    .items_center()
                    .h_full()
                    .flex_none()
                    .cursor_pointer()
                    .hover(|b| b.bg(rgb(0x55585a)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |v, e: &MouseDownEvent, w, cx| {
                            cx.stop_propagation();
                            v.focus.focus(w, cx);
                            if v.menu == Some(i) && !v.menus.context {
                                v.dismiss_menu();
                            } else {
                                v.open_header(i, e.position);
                            }
                            cx.notify()
                        }),
                    )
                    .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, _, cx| {
                        if v.menu.is_some_and(|m| m < 8 && m != i)
                            && !v.menus.context
                            && v.menus.moved(e.position)
                        {
                            v.open_header(i, e.position);
                            cx.notify()
                        }
                    }))
                    .border_0()
                    .text_size(px(11.))
                    .px(px(2.))
                    .bg(rgb(if self.menu == Some(i) && !self.menus.context {
                        0x636363
                    } else {
                        BAR
                    })),
            );
        }
        let p = self.views.current;
        let top_status =
            matches!(p.page, Page::Editor | Page::Split) && !p.hide_summary && width >= 1090.;
        let compact_controls = if expanded {
            frame = frame.child(
                pack()
                    .h(px(28.))
                    .px_1()
                    .bg(rgb(0x30353a))
                    .child(label("◢", RED).text_size(px(19.)).w(px(25.)))
                    .child(div().w(px(46.)))
                    .child(caption)
                    .child(controls),
            );
            None
        } else {
            menu = menu.child(caption.min_w(px(88.)).bg(rgb(0x30353a)).mx_1());
            Some(controls)
        };
        menu = menu
            .when(
                top_status
                    || (!expanded
                        && matches!(p.page, Page::Editor | Page::Split)
                        && !p.hide_summary),
                |b| b.child(self.session_status(true).text_center()),
            )
            .when(!top_status && expanded, |b| b.child(div().flex_1()))
            .when_some(self.state.as_ref(), |m, s| {
                let rate = s.model.rate;
                let block = s.snap.session.block_size;
                m.when(width > if expanded { 1190. } else { 1510. }, |m| {
                    m.child(label(
                        crate::i18n::message(
                            "JACK    •    Сдвиг −{}    Буфер  {:.1} мс     ",
                            &[
                                format_args!("{}", self.residual),
                                format_args!("{:.1}", block as f64 * 1000. / rate as f64),
                            ],
                        ),
                        MUTED,
                    ))
                })
                .child(label(
                    crate::i18n::message(
                        "Аудио  {:.1} кГц    {} отсч.    FX × {}     ",
                        &[
                            format_args!("{:.1}", rate as f64 / 1000.),
                            format_args!("{}", block),
                            format_args!("{}", s.ports.plugins),
                        ],
                    ),
                    INK,
                ))
                .child(self.xrun_readout(cx, s, false))
                .when_some(self.host_audio_alert(false), |m, alert| m.child(alert))
            });
        frame.child(menu.when_some(compact_controls, |m, b| m.child(b)))
    }
    pub(super) fn captions(i: usize) -> &'static [(&'static str, &'static str)] {
        match i {
            0 => &[
                ("Сохранить", "Ctrl+S"),
                ("Скопировать путь", ""),
                ("Закрыть", ""),
                ("Быстрый экспорт…", "Ctrl+E"),
                ("Экспортировать аудио…", "Alt+E"),
                ("Экспортировать стемы…", "Alt+Shift+E"),
                (
                    "Сделать снимок и работать с текущей версией…",
                    "Ctrl+Shift+S",
                ),
                ("Сделать снимок и перейти к новой версии…", ""),
                ("Импортировать аудио- и MIDI-файлы…", "Ctrl+I"),
                ("Создать…", "Ctrl+N"),
                ("Открыть…", "Ctrl+O"),
                ("Недавние сессии…", "Ctrl+Shift+O"),
                ("Импортировать субтитры…", ""),
                ("Экспортировать MIDI…", ""),
                ("Анализатор и нормализатор громкости…", ""),
                ("Использовать секцию мониторинга", ""),
                ("Молча", ""),
                ("Тише", ""),
                ("Моно", "Ctrl+Alt+M"),
                ("Свойства…", "Alt+O"),
                ("Конец сессии по последнему региону", ""),
                ("Плагины и Windows VST…", ""),
            ],
            1 => &[
                ("Воспроизведение / стоп", "Пробел"),
                ("Перейти в начало", "Home"),
                ("Предыдущий регион", "←"),
                ("Следующий регион", "→"),
                ("Повторить реплику", "Alt+R"),
                ("Добавить метку…", "Ctrl+M"),
                ("Добавить диапазон…", "Ctrl+Shift+M"),
                ("К предыдущей метке", "Ctrl+["),
                ("К следующей метке", "Ctrl+]"),
                ("Автовход", ""),
                ("Автовоспроизведение", "Ctrl+7"),
                ("Снять соло", ""),
                ("Сбросить пики", ""),
                ("Воспроизвести выделение", "Alt+Пробел"),
                ("Задать петлю по выделению", "]"),
                ("Задать границы врезки", "["),
                ("Зациклить", "L"),
                ("Автовозврат", "7"),
                ("Метроном", "`"),
                ("Выделить регионы в петле", "Ctrl+L"),
                ("Выделить регионы во врезке", "Shift+D"),
                ("От точки правки и обратно", "Ctrl+Shift+Пробел"),
                ("Остановить зависшие MIDI-ноты", ""),
                ("Врезка", "8"),
                ("Врезка в начале", ""),
                ("Выход из записи в конце", ""),
                ("Обновить аудиопорты", ""),
                ("Запись по петле", "Alt+Shift+R"),
                ("Предыдущая реплика", "Alt+←"),
                ("Следующая реплика", "Alt+→"),
                ("Перейти в конец", "End"),
            ],
            2 => &[
                ("Отменить", "Ctrl+Z"),
                ("Вернуть", "Ctrl+R"),
                ("Копировать аудио", "Ctrl+C"),
                ("Вырезать аудио", "Ctrl+X"),
                ("Вставить у головки", "Ctrl+V"),
                ("Отменить выделение", "Alt+Z"),
                ("Вернуть выделение", "Alt+Shift+Z"),
                ("Все видимые дорожки", "Ctrl+T"),
                ("Инвертировать дорожки", "Ctrl+Shift+I"),
                ("Снять выделение", "Esc"),
                ("Все аудиорегионы", "Ctrl+A"),
                ("Затронутые регионы", "U"),
                ("Полностью внутри", "Ctrl+U"),
                ("Параметры…", "Ctrl+Alt+P"),
                ("Удалить", "Delete"),
                ("Разбить", "S"),
                ("Указатель воспроизведения", ""),
                ("Мышь", ""),
                ("Переключить прилипание", "4"),
                ("Универсальный режим", "3"),
                ("Показывать полосу автоматизации при касании", ""),
                ("Вставить время по выделению", ""),
                ("Удалить время по выделению", ""),
            ],
            7 => &[
                ("Разделить у курсора", "S"),
                ("Дублировать", "Ctrl+D"),
                ("Заглушить / вернуть", "M"),
                ("Усилить на 1 дБ", "]"),
                ("Ослабить на 1 дБ", "["),
                ("Фейд входа к курсору", "I"),
                ("Фейд выхода от курсора", "U"),
                ("Кроссфейд слева", "Shift+I"),
                ("Кроссфейд справа", "Shift+U"),
                ("Удалить область", "Del"),
                ("Убрать фейд входа", ""),
                ("Убрать фейд выхода", ""),
                ("Включить / выключить огибающую", ""),
                ("Копировать аудио", "Ctrl+C"),
                ("Вырезать аудио", "Ctrl+X"),
                ("Вставить у головки", "Ctrl+V"),
                ("Слои", "▸"),
                ("Положение", "▸"),
                ("Переименовать…", "Alt+9"),
                ("Обратить полярность", ""),
                ("Нормировать…", "Alt+3"),
                ("Переключить непрозрачность", "Alt+0"),
                ("Переход по выделению", "/"),
                ("Длина входа до точки правки", "Ctrl+/"),
                ("Длина выхода от точки правки", "Ctrl+\\"),
                ("Продублировать несколько раз…", "Alt+D"),
                ("Вырезать тишину…", "Alt+Shift+X"),
                ("В обратном направлении", "Alt+4"),
                ("Изменить высоту тона…", "Alt+8"),
                ("Изменить длительность…", "T"),
                ("Анализ атак…", "Alt+F"),
                ("Свойства области…", ""),
                ("Влево на заданный шаг", "Num −"),
                ("Вправо на заданный шаг", "Num +"),
                ("На отсчёт влево", ","),
                ("На отсчёт вправо", "."),
                ("На самый верх", ""),
                ("Поднять", ""),
                ("Опустить", ""),
                ("В самый низ", ""),
                ("Зафиксировать положение", ""),
                ("Задать точку синхронизации", "V"),
                ("К точке синхронизации", ""),
                ("Убрать точку", "Alt+V"),
                ("Сгруппировать выбранные области", "Ctrl+G"),
                ("Разгруппировать области", "Ctrl+Shift+G"),
                ("Сбросить усиление", ""),
                ("Сбросить огибающую", ""),
                ("Обрезать начало в точке правки", "J"),
                ("Обрезать конец в точке правки", "K"),
                ("До конца предыдущей области", "Ctrl+J"),
                ("До начала следующей области", "Ctrl+K"),
                ("Спектральный анализ…", ""),
                ("Анализ громкости…", ""),
                ("К предыдущему XRUN", ""),
                ("К следующему XRUN", ""),
            ],
            3 => &[
                ("Увеличить высоту", ""),
                ("Уменьшить высоту", ""),
                ("Показать все каналы", ""),
                ("Полоса редактора", "Shift+E"),
                ("Списки редактора", "Shift+L"),
                ("Добавить дорожку, шину…", "Ctrl+Shift+N"),
                ("Плейлисты", "▸"),
                ("Вставить время по выделению", ""),
                ("Удалить время по выделению", ""),
                ("Автоматизация следует за регионами", ""),
                ("Вернуть высоту выбранных дорожек", ""),
                ("Найти и показать дорожку или шину…", "Ctrl+Shift+L"),
                ("Переключить готовность к записи", "Shift+B"),
                ("Переключить соло", "Alt+S"),
                ("Переключить приглушение", ""),
                ("Поднять выбранные дорожки", "Ctrl+↑"),
                ("Опустить выбранные дорожки", "Ctrl+↓"),
                ("Скрыть выбранные дорожки", ""),
                ("Уместить выделение по вертикали", ""),
                ("Продублировать дорожки или шины…", ""),
                ("Активно", ""),
                ("Удалить дорожки или шины…", ""),
                ("Заморозить", ""),
                ("Вставить выделенную область", ""),
                ("Вставить существующие данные", ""),
            ],
            4 => &[
                ("Режим слежения", "F"),
                ("Уменьшение движения", "Shift+F"),
                ("Видеолинейка", ""),
                ("Список микшера", ""),
                ("Микшер сверху / снизу", ""),
                ("Вернуть стандартный вид", "Ctrl+0"),
                ("Отменить вид", "Ctrl+Alt+Z"),
                ("Вернуть вид", "Ctrl+Alt+Shift+Z"),
                ("Прежние клавиши Radour", ""),
                ("Волна по модулю", ""),
                ("Нулевая линия волны", ""),
                ("Учитывать фейды и огибающие", ""),
                ("Панель реплик", ""),
                ("Панель правки области", ""),
                ("На полный экран", "Ctrl+Alt+F"),
                ("Увеличить", "="),
                ("Уменьшить", "−"),
                ("Показать всё", "0"),
                ("Масштабировать до выделения", "Z"),
                ("Переключить состояния масштаба", "Shift+Z"),
                ("Следующий вариант фокуса", ""),
                ("Прокрутить дорожки вниз", "Page Down"),
                ("Прокрутить дорожки вверх", "Page Up"),
                ("Прокрутить вперёд", "Shift+Page Down"),
                ("Прокрутить назад", "Shift+Page Up"),
                ("Перекрывают друг друга", ""),
                ("В стопке", ""),
                ("Показать существующую на канале", ""),
                ("Показать все параметры канала", ""),
                ("Скрыть автоматизацию канала", ""),
                ("Логарифмический масштаб", ""),
                ("Среднеквадратический уровень (RMS)", ""),
                ("Увеличить амплитуду на экране", ""),
                ("Уменьшить амплитуду на экране", ""),
                ("Сбросить масштаб амплитуды", ""),
                ("Перейти к сэмплу…", ""),
                ("Показывать сводку", "Shift+S"),
                ("Показывать вертикальную сводку", "Shift+V"),
            ],
            5 => &[
                ("Редактор", "F3"),
                ("Микшер", "F4"),
                ("Редактор + микшер", "F5"),
                ("Устройства", "F6"),
                ("Видео", "F7"),
                ("Piano roll", "F8"),
                ("Рекордер", "F9"),
                ("Очередь", "F10"),
                ("Отделить / вернуть видео", "F11"),
                ("Звуковые соединения…", "Alt+Shift+A"),
                ("MIDI-соединения…", "Alt+Shift+M"),
                ("Клавиатурные комбинации…", ""),
                ("Панель индикаторов", "Alt+B"),
                ("Анализатор в реальном времени", "Alt+Shift+F"),
                ("Большой счётчик", ""),
                ("Управление транспортом", ""),
                ("Позиции", "Alt+L"),
                ("Загрузка процессора плагинами", ""),
                ("Виртуальная MIDI-клавиатура", "Alt+K"),
                ("Журнал MIDI-событий", ""),
                ("Управление плагинами", ""),
                ("Замечания…", "Alt+J"),
            ],
            19 => &[
                ("Перейти к реплике", ""),
                ("Прослушать точно по границам", ""),
                ("Прослушать с отступами", ""),
                ("Выделить время реплики", ""),
                ("Выделить все реплики роли", ""),
                ("Границы петли по реплике", ""),
                ("Границы врезки по реплике", ""),
                ("Роли и субтитры…", ""),
                ("Изменить текст реплики…", ""),
            ],
            20 => &[
                ("Без отступа", ""),
                ("250 мс", ""),
                ("500 мс", ""),
                ("1 с", ""),
                ("2 с", ""),
                ("5 с", ""),
            ],
            18 => &[
                ("Воспроизвести с предпуском", ""),
                ("Начать запись", "Shift+Пробел"),
                ("Записывать с предпуском", "Shift+<"),
                ("Записывать с отсчётом", "Shift+>"),
                ("Предпуск 0,5 с", ""),
                ("Предпуск 1 с", ""),
                ("Предпуск 2 с", ""),
                ("Предпуск 5 с", ""),
                ("Предпуск 1 такт", ""),
                ("Предпуск 2 такта", ""),
                ("Остановиться и забыть захват", "Ctrl+Пробел"),
            ],
            17 | 23 => &[
                ("Вручную", ""),
                ("Проигрывание", ""),
                ("Запись", "Write"),
                ("Касание", "Touch"),
                ("Запирание", "Latch"),
            ],
            16 => &[
                ("Вручную", ""),
                ("Чтение", ""),
                ("Начать Touch · пока держу", ""),
                ("Начать Latch · до стопа", ""),
                ("Начать Write · весь проход", ""),
                ("Завершить проход", "Пробел"),
                ("Отменить проход", "Esc"),
            ],
            15 => &[
                ("Назад ×1", "Shift+↓"),
                ("Назад ×0,5", ""),
                ("Стоп", ""),
                ("Вперёд ×0,5", ""),
                ("Обычная скорость ×1", "Shift+↑"),
                ("Вперёд ×1,5", ""),
                ("Вперёд ×2", ""),
                ("Предел ползунка ×2", ""),
                ("Предел ползунка ×1,5", ""),
            ],
            22 => &[
                ("Раньше", "←"),
                ("Позже", "→"),
                ("На полтона ниже", "↓"),
                ("На полтона выше", "↑"),
                ("Укоротить", "Shift+←"),
                ("Удлинить", "Shift+→"),
                ("Тише на 5", ""),
                ("Громче на 5", ""),
                ("К сетке", "Q"),
                ("Удалить", "Delete"),
                ("На октаву ниже", "Shift+↓"),
                ("На октаву выше", "Shift+↑"),
                ("Легато", ""),
                ("Убрать перекрытия", ""),
                ("Выделить все ноты", "Ctrl+A"),
                ("Дублировать", "Ctrl+D"),
            ],
            _ => &[("Сочетания клавиш", ""), ("О сборке", "")],
        }
    }
    pub(super) fn checked_menu(&self, i: usize, j: usize) -> bool {
        let p = self.views.current;
        if i == 0 && (15..=18).contains(&j) {
            return self
                .state
                .as_ref()
                .and_then(|s| s.music.room.as_ref())
                .is_some_and(|r| match j {
                    15 => true,
                    16 => r.cut,
                    17 => r.dim,
                    _ => r.mono,
                });
        }
        if i == 20 {
            return dialogue::TAILS.get(j) == Some(&p.cue_tail);
        }
        if i == 18 {
            return j >= 4 && RecordLead::CHOICES.get(j - 4) == Some(&p.record_lead);
        }
        if i == 23 {
            return self.mode_checked(j);
        }
        if i == 17 {
            return self.fader_menu_checked(fader_pass::STRIP_ACTION[j]);
        }
        if i == 16 {
            return self.fader_menu_checked(j);
        }
        matches!((i,j),(1,9) if self.state.as_ref().is_some_and(|s|s.music.auto_input))
            | matches!((i,j),(1,10) if self.state.as_ref().is_some_and(|s|s.snap.session.transport.auto_play))
            | matches!((i,j),(1,16..=18) if self.state.as_ref().and_then(|s|s.snap.session.transport.analysis.as_ref()).is_some_and(|a|match j{16=>a.loop_play,17=>a.auto_return,_=>a.click}))
            | matches!((i,j),(1,23..=25) if self.state.as_ref().is_some_and(|s|match j{23=>s.music.punch_in&&s.music.punch_out,24=>s.music.punch_in,_=>s.music.punch_out}))
            | matches!((i,j),(15,0..=6) if self.shuttle_speed()==shuttle::RATES[j])
            | matches!((i,j),(15,7|8) if p.limit_shuttle==(j==8))
            | matches!((i,j),(2,16) if p.edit_at_head)
            | matches!((i,j),(2,17) if !p.edit_at_head)
            | matches!((i,j),(2,18) if p.timing.snap)
            | matches!((i,j),(2,19) if self.edit.smart())
            | matches!((i,j),(2,20) if p.follow_knob)
            | matches!((i,j),(9,k) if rulers::GRIDS.get(k).is_some_and(|(g,_)|*g==p.timing.grid))
            | matches!((i,j),(3,12) if self.armed_for(&self.selected))
            | matches!((i,j),(3,20) if self.state.as_ref().is_some_and(|s|s.music.console.iter().any(|r|r.id==self.selected&&r.active)))
            | matches!((i,j),(3,13|14) if self.state.as_ref().is_some_and(|s|s.music.console.iter().any(|r|r.id==self.selected&&if j==13{r.solo}else{r.mute})))
            | matches!((i,j),(10,k) if self.views.tracks.height(&self.selected)==Some(rulers::HEIGHTS[k].1))
            | matches!((i,j),(3,3) if p.strip)
            | matches!((i,j),(3,4) if p.regions)
            | matches!((i,j),(3,9) if self.state.as_ref().is_some_and(|s|s.snap.session.follow_regions))
            | matches!((i,j),(11|12,k) if p.timing.clocks[i-11]==rulers::CLOCKS[k].0)
            | matches!((i,j),(13,k) if p.timing.visible(rulers::PANELS[k].0))
            | matches!((i,j),(14,k) if p.zoom_focus==navigation::FOCUS[k].0)
            | matches!((i,j),(4,25|26) if self.views.tracks.stacked(&self.selected)==(j==26))
            | matches!((i,j),(4,30) if p.log_wave)
            | matches!((i,j),(4,31) if p.rms)
            | matches!((i,j),(4,36) if !p.hide_summary)
            | matches!((i,j),(4,37) if p.vertical_summary)
            | matches!((i,j),(4,1) if p.reduced)
            | matches!((i,j),(4,2) if p.ruler)
            | matches!((i,j),(4,3) if p.routes)
            | matches!((i,j),(4,4) if p.mixer_top)
            | matches!((i,j),(4,8) if p.lab_keys)
            | matches!((i,j),(4,9) if p.rectified)
            | matches!((i,j),(4,10) if !p.hide_zero)
            | matches!((i,j),(4,11) if !p.raw_wave)
            | matches!((i,j),(4,12) if p.cue_tools)
            | matches!((i,j),(4,13) if p.clip_tools)
            | matches!((i,j),(5,0) if p.page==Page::Editor)
            | matches!((i,j),(5,1) if p.page==Page::Mixer)
            | matches!((i,j),(5,2) if p.page==Page::Split)
            | matches!((i,j),(5,3) if p.devices)
            | matches!((i,j),(5,4) if p.video)
            | matches!((i,j),(5,5) if p.page==Page::Piano)
            | matches!((i,j),(5,6) if p.page==Page::Recorder)
            | matches!((i,j),(5,7) if p.page==Page::Cues)
            | matches!((i,j),(5,8) if self.float.is_some())
            | matches!((i,j),(5,12) if self.meterbridge.visible)
            | matches!((i,j),(5,13) if self.rta.visible())
            | matches!((i,j),(5,14) if self.big_clock.visible)
            | matches!((i,j),(5,15) if self.transport_pad.visible)
            | matches!((i,j),(5,16) if self.locations.visible)
            | matches!((i,j),(5,17) if self.loads.panel.visible)
            | matches!((i,j),(5,18) if self.keys.panel.visible)
            | matches!((i,j),(5,19) if self.midi_log.panel.visible)
    }
    pub(super) fn menu_action(
        &mut self,
        i: usize,
        j: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (i, j) {
            (23, n) => self.apply_mode(n),
            (22, n) => self.note_action(n),
            (16, n) => self.run_fader_menu(n, false),
            (17, n) => self.run_fader_menu(fader_pass::STRIP_ACTION[n], true),
            (0, 21) => self.windows_vst(),
            (0, 20) => self.send(Action::Music(json!({"op":"session.fit_end"}))),
            (0, 8) => self.open_import(cx),
            (0, 9..=11) => self.startup(11 - j, cx),
            (0, 6 | 7) => self.open_version(j == 7),
            (0, 3..=5) => self.open_export(j - 3),
            (0, 0) => self.send(Action::Save),
            (0, 1) => self.copy_path(cx),
            (0, 2) => {
                if self.close() {
                    w.remove_window()
                }
            }
            (0, 12) | (19, 7) => self.show_preferences(6),
            (0, 13) => self.open_export(3),
            (0, 14) => self.open_export(4),
            (0, 19) => self.open_settings(),
            (0, 15) => self.send(Action::Console(
                json!({"op":"console.room","enabled":!self.checked_menu(i,j)}),
            )),
            (0, 16..=18) => {
                self.room_switch(["cut", "dim", "mono"][j - 16], 0, !self.checked_menu(i, j))
            }
            (19, j) => self.dialogue_action(j),
            (20, j) => self.change(|p| p.cue_tail = dialogue::TAILS[j]),
            (21, j) => {
                self.editor_view_command(j / 2 + 1, if j % 2 == 0 { "save" } else { "recall" })
            }
            (18, 0) => self.send(Action::Control(
                json!({"op":"transport.preroll","lead":self.views.current.record_lead.key()}),
            )),
            (18, 1) => self.record(),
            (18, 10) => self.send(Action::AbortCapture),
            (18, 2) => self.capture_with_lead(false, Some(self.views.current.record_lead.key())),
            (18, 3) => self.capture_with_lead(false, Some("count")),
            (18, 4..=9) => self.change(|p| p.record_lead = RecordLead::CHOICES[j - 4]),
            (1, 0) => self.toggle(),
            (1, 1) => self.session_edge(false),
            (1, 13..=22) => self.transport_action(
                [
                    "once",
                    "set_loop",
                    "set_punch",
                    "loop",
                    "return",
                    "click",
                    "in_loop",
                    "in_punch",
                    "from",
                    "panic",
                ][j - 13],
            ),
            (1, 23..=25) => self.transport_action(["punch", "in", "out"][j - 23]),
            (1, 26) => self.send(Action::Ports),
            (1, 27) => self.start_capture(true),
            (15, 0..=6) => self.shuttle_to(shuttle::RATES[j]),
            (15, 7 | 8) => self.change(|p| p.limit_shuttle = j == 8),
            (1, 2) => self.jump(false),
            (1, 3) => self.jump(true),
            (1, 4) => self.send(Action::Step(0)),
            (1, 28 | 29) => self.send(Action::Step(if j == 29 { 1 } else { -1 })),
            (1, 30) => self.session_edge(true),
            (5, 11) => self.show_preferences(3),
            (5, 12) => self.meterbridge.visible = !self.meterbridge.visible,
            (5, 13) => self.rta.toggle(),
            (5, 14) => self.big_clock.visible = !self.big_clock.visible,
            (5, 15) => self.transport_pad.visible = !self.transport_pad.visible,
            (5, 16) => self.locations.visible = !self.locations.visible,
            (5, 17) => self.loads.panel.visible = !self.loads.panel.visible,
            (5, 18) => self.keys.panel.visible = !self.keys.panel.visible,
            (5, 19) => self.midi_log.panel.visible = !self.midi_log.panel.visible,
            (5, 20) => self.show_manager(),
            (5, 21) => self.open_notes(),
            (1, 5 | 6) => {
                if let Some(s) = &self.state {
                    self.begin_add(
                        s.snap.session.transport.sample,
                        j == 6,
                        point(px(300.), px(156.)),
                    );
                }
            }
            (1, 7 | 8) => self.hop(false, j == 8),
            (1, 9 | 11 | 12) => self.transport_switch(j),
            (1, 10) => {
                if let Some(s) = &self.state {
                    self.send(Action::AutoPlay(!s.snap.session.transport.auto_play))
                }
            }
            (2, 13) => self.show_preferences(0),
            (2, 14 | 15) => self.delete_or_split(j == 15),
            (2, 16 | 17) => self.change(|p| p.edit_at_head = j == 16),
            (2, 18) => self.change(|p| p.timing.snap = !p.timing.snap),
            (2, 19) => self.edit.toggle_smart(),
            (2, 20) => self.change(|p| p.follow_knob = !p.follow_knob),
            (2, 21 | 22) => self.time_edit(if j == 21 { "insert" } else { "delete" }),
            (9, k) => self.change(|p| p.timing.grid = rulers::GRIDS[k].0),
            (2, 0) => self.send(Action::Undo),
            (2, 1) => self.send(Action::Redo),
            (2, 2) | (7, 13) => self.copy_audio(false),
            (2, 3) | (7, 14) => self.copy_audio(true),
            (2, 4) | (7, 15) => self.paste_audio(self.menu_sample),
            (2, 5 | 6) => {
                if let Err(msg) = self.selection_step(j == 6) {
                    self.status = msg
                }
            }
            (2, 7..=9) => {
                if let Err(msg) = self.select_lanes(["all", "invert", "clear"][j - 7]) {
                    self.status = msg
                }
            }
            (2, 10..=12) => self.collect_objects(j == 10, j == 12),
            (3, 0 | 1) => self.step_lane_height(j == 0),
            (3, 10) => self.track_height(0),
            (3, 11) => self.open_finder(),
            (3, 12) => self.toggle_track_record(),
            (3, 13 | 14) => self.switch_selected(j == 13),
            (3, 15 | 16) => self.shift_tracks(if j == 15 { "up" } else { "down" }),
            (3, 17) => self.hide_selection(),
            (3, 18) => self.fit_selection(),
            (3, 19) => self.open_duplicate(None),
            (3, 20) => self.switch_route(&self.selected.clone()),
            (3, 21) => self.open_remove(None),
            (3, 22) => self.toggle_freeze(&self.selected.clone()),
            (3, 23) => {
                if let Some(at) = self.menu_sample
                    && let Some(src) = self.chosen_material(at)
                {
                    self.drop_material(&src, &self.selected.clone(), at);
                }
            }
            (3, 24) => self.import_here(cx),
            (10, k) => self.track_height(rulers::HEIGHTS[k].1),
            (3, 2) => self.reveal_all(),
            (3, 3) => self.change(|p| p.strip = !p.strip),
            (3, 4) => self.change(|p| p.regions = !p.regions),
            (3, 5) => self.add_channels(None),
            (3, 6) => self.playlist_sets(),
            (3, 7 | 8) => self.time_edit(if j == 7 { "insert" } else { "delete" }),
            (3, 9) => {
                if let Some(s) = &self.state {
                    self.send(Action::Clip(
                        json!({"op":"automation.follow","enabled":!s.snap.session.follow_regions}),
                    ))
                }
            }
            (11 | 12, k) => self.change(|p| p.timing.clocks[i - 11] = rulers::CLOCKS[k].0),
            (13, k) => {
                let name = rulers::PANELS[k].0;
                let visible = !self.views.current.timing.visible(name);
                if let Err(message) =
                    self.workspace("workspace.panel", json!({"panel":name,"enabled":visible}))
                {
                    self.status = message;
                }
            }
            (14, k) => self.change(|p| p.zoom_focus = navigation::FOCUS[k].0),
            (4, 14) => w.toggle_fullscreen(),
            (4, 15..=19) => self.go_view(["in", "out", "all", "selection", "toggle"][j - 15]),
            (4, 20) => self.change(|p| p.zoom_focus = p.zoom_focus.next()),
            (4, 21..=24) => self.go_view(["down", "up", "forward", "back"][j - 21]),
            (4, 25 | 26) => self.channel_view(&self.selected.clone(), |l| l.stacked = j == 26),
            (4, 27..=29) => {
                if let Err(message) =
                    self.automation_set(&self.selected.clone(), ["existing", "all", "hide"][j - 27])
                {
                    self.status = message;
                }
            }
            (4, 30) => self.change(|p| p.log_wave = !p.log_wave),
            (4, 31) => self.change(|p| p.rms = !p.rms),
            (4, 32..=34) => self.change(|p| {
                p.wave = match j {
                    32 => (p.wave * 2).min(8),
                    33 => (p.wave / 2).max(1),
                    _ => 1,
                }
            }),
            (4, 35) => self.show_locate(),
            (4, 36) => self.change(|p| p.hide_summary = !p.hide_summary),
            (4, 37) => self.change(|p| p.vertical_summary = !p.vertical_summary),
            (4, 0) => self.change(|p| p.follow = p.follow.next()),
            (4, 1) => self.change(|p| p.reduced = !p.reduced),
            (4, 2) => self.change(|p| p.ruler = !p.ruler),
            (4, 3) => self.change(|p| p.routes = !p.routes),
            (4, 4) => self.change(|p| p.mixer_top = !p.mixer_top),
            (4, 5) => {
                let _ = self.workspace("workspace.reset", json!({}));
            }
            (4, 6 | 7) => {
                let _ = self.workspace("workspace.history", json!({"redo":j==7}));
            }
            (4, 8) => self.change(|p| p.lab_keys = !p.lab_keys),
            (4, 9) => self.change(|p| p.rectified = !p.rectified),
            (4, 10) => self.change(|p| p.hide_zero = !p.hide_zero),
            (4, 11) => self.change(|p| p.raw_wave = !p.raw_wave),
            (4, 12) => self.change(|p| {
                p.cue_tools = !p.cue_tools;
                if p.cue_tools {
                    p.timing.dialogue = true
                }
            }),
            (4, 13) => self.change(|p| p.clip_tools = !p.clip_tools),
            (5, 0) => self.show(Page::Editor),
            (5, 1) => self.show(Page::Mixer),
            (5, 2) => self.show(Page::Split),
            (5, 3) => self.toggle_devices(),
            (5, 4) => self.toggle_video(),
            (5, 5) => self.show(Page::Piano),
            (5, 6) => self.show(Page::Recorder),
            (5, 7) => self.show(Page::Cues),
            (5, 8) => self.float_video(w, cx),
            (5, 9 | 10) => self.open_connections(j == 10),
            (6, 0 | 1) => self.show_preferences(3 + j),
            (7, 0..=2 | 9 | 18 | 21 | 48 | 49)
                if self.active_midi().is_some() && self.edit.range.is_none() =>
            {
                use midi_region::Command::*;
                let at = self.state.as_ref().map_or(0, |s| self.edit_point(s));
                let op = match j {
                    0 => Split,
                    1 => Duplicate,
                    2 => Mute,
                    9 => Delete,
                    18 => Rename,
                    21 => Opacity,
                    48 => Left,
                    _ => Right,
                };
                self.midi_action(op, at)
            }
            (7, 18) => self.rename_region(),
            (7, 22) => self.range_fade(),
            (7, 23 | 24) => self.resize_edges(j == 23),
            (7, 25) => self.repeat_dialog(),
            (7, 1) if self.edit.range.is_some() => self.repeat_audio(1.),
            (7, 26) => self.open_silence(),
            (7, 30) => self.open_onsets(),
            (7, 52) => self.open_compare(),
            (7, 53) => self.open_measurements(),
            (7, 31) => self.open_properties(self.menu_at),
            (7, 32 | 33) => self.nudge_target(j == 33, false),
            (7, 34 | 35) => self.nudge_objects(if j == 34 { -1 } else { 1 }),
            (7, 36..=43 | 54 | 55) => self.arrange_region(j),
            (7, 44 | 45) => self.link_regions(j == 44),
            (7, 48..=51) => self.trim_selected(j - 48),
            (7, 12 | 46 | 47) => {
                if let Some((tracks, regions)) = self.region_address() {
                    let mode = match j {
                        12 => "toggle_envelope",
                        46 => "unity",
                        _ => "reset_envelope",
                    };
                    self.send(Action::Clip(
                        json!({"op":"clip.objects","tracks":tracks,"regions":regions,"mode":mode}),
                    ))
                }
            }
            (7, 27) => self.reverse_regions(),
            (7, 28 | 29) => self.open_timefx(j == 28, None),
            (7, _) => self.region_action(j),
            _ => {
                self.status = format!(
                    "Radour {}    •    Rust + GPUI    •    Ardour 9.8    •    GPL v3",
                    crate::VERSION.trim()
                )
            }
        }
    }
    fn copy_path(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = &self.path {
            cx.write_to_clipboard(ClipboardItem::new_string(file.display().to_string()));
            self.status = crate::tr("Путь к копии в буфере обмена").into();
        }
    }
    fn transport(&self, cx: &Context<Self>, s: &State, width: f32, p: Layout) -> Div {
        let t = &s.snap.session.transport;
        let a = t.analysis.as_ref();
        let rec = s.punch.is_some();
        let db = if rec {
            self.input_peak
        } else {
            t.master_peak_db
        };
        let running = t.rolling;
        let tiny = width < 1140.;
        let io = if tiny {
            76.
        } else if width < 1520. {
            116.
        } else {
            125.
        };
        let clocks = if tiny { 135. } else { 167. };
        let button = |id, text: &'static str, on, f: fn(&mut Live)| {
            tool(cx, id, text, on, move |v, _, _| f(v))
                .h(px(26.))
                .w(px(27.))
                .px_0()
        };
        let looping = a.is_some_and(|a| a.loop_play);
        let once = a.is_some_and(|a| a.range_play);
        let key = |id: &'static str, icon, caption: &'static str, on, f: fn(&mut Live)| {
            icon_btn(
                cx,
                id,
                icon,
                self.views.current.bindings.tooltip(id, caption),
                on,
                f,
            )
            .w(px(20.5))
            .h(px(26.))
            .when(on, |b| b.bg(shade(0x235928, 0x3fca48)))
        };
        let edge = |end: bool| {
            let b = if end {
                key(
                    "end",
                    Icon::End,
                    crate::tr("В конец сессии  End  ·  ПКМ к следующему региону"),
                    false,
                    |v| v.session_edge(true),
                )
            } else {
                key(
                    "home",
                    Icon::Start,
                    crate::tr("В начало сессии  Home  ·  ПКМ к предыдущему региону"),
                    false,
                    |v| v.session_edge(false),
                )
            };
            b.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, _e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    v.jump(end);
                    cx.notify()
                }),
            )
        };
        let controls = pack()
            .child(key(
                "midi-panic",
                Icon::Panic,
                crate::tr("Остановить зависшие MIDI-ноты"),
                false,
                |v| v.transport_action("panic"),
            ))
            .child(key(
                "click",
                Icon::Metronome,
                crate::tr("Метроном  `"),
                a.is_some_and(|a| a.click),
                |v| v.transport_action("click"),
            ))
            .child(edge(false))
            .child(edge(true))
            .child(key(
                "loop",
                Icon::Loop,
                crate::tr("Петля  L  ·  Границы по выделению  ]"),
                looping,
                |v| v.transport_action("loop"),
            ))
            .child(key(
                "play-selection",
                Icon::PlayRange,
                crate::tr("Воспроизвести выделение  Alt+Пробел"),
                once,
                |v| v.transport_action("once"),
            ))
            .child(key(
                "play",
                Icon::Play,
                crate::tr("Воспроизведение  Пробел"),
                running && !looping && !once,
                Live::toggle,
            ))
            .child(key(
                "stop",
                Icon::Stop,
                crate::tr("Стоп  Пробел"),
                t.stopped,
                |v| v.send(Action::Stop),
            ))
            .child(
                key(
                    "record",
                    Icon::Record,
                    crate::tr(
                        "Запись · Shift+Space · ПКМ для режима · Alt+Shift+R для дублей по петле",
                    ),
                    rec,
                    Live::record,
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|v, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let route = v.record_targets.first().unwrap_or(&v.selected).clone();
                        if !route.is_empty() {
                            v.pick(patchbay::Picker::Take(route), e.position);
                        }
                        cx.notify()
                    }),
                )
                .w(px(22.))
                .text_color(rgb(if rec { INK } else { RED }))
                .bg(if t.recording {
                    shade(0xba0d0d, 0xfa2e2e)
                } else if rec {
                    shade(0xb24b28, 0x7a381c)
                } else if !self.record_targets.is_empty() {
                    shade(0xb13738, 0x812324)
                } else {
                    shade(0x684343, 0x463031)
                })
                .when(!rec && !self.record_targets.is_empty(), |b| {
                    b.border_color(rgb(RED)).text_color(rgb(0xffffff))
                }),
            );
        let lower = pack()
            .child(
                icon_btn(
                    cx,
                    "auto-return",
                    Icon::AutoReturn,
                    crate::tr("Автовозврат  7"),
                    a.is_some_and(|a| a.auto_return),
                    |v| v.transport_action("return"),
                )
                .w(px(26.))
                .h(px(24.)),
            )
            .child(button("undo", "↶", false, |v| v.send(Action::Undo)))
            .child(button("redo", "↷", false, |v| v.send(Action::Redo)))
            .child(self.shuttle_rail(cx))
            .child(
                tool(cx, "auto", crate::tr("Авто ▶"), t.auto_play, {
                    let auto = t.auto_play;
                    move |v, _, _| v.send(Action::AutoPlay(!auto))
                })
                .w(px(51.))
                .tooltip({
                    let tip = self.views.current.bindings.tooltip(
                        "auto",
                        crate::tr("Автовоспроизведение после перехода  Ctrl+7"),
                    );
                    move |_, app| app.new(|_| icons::Hint(tip.clone())).into()
                })
                .px_0()
                .h(px(24.)),
            );
        let input = self
            .input
            .clone()
            .unwrap_or_else(|| crate::tr("Выбрать вход").into());
        let target = s
            .music
            .console
            .iter()
            .find(|r| Some(&r.id) == self.record_targets.first());
        let output = if s.ports.pairs.contains(&s.ports.active_output) {
            s.ports.active_output[0].clone()
        } else {
            crate::tr("Выбрать выход").into()
        };
        let compact = |s: &str| {
            let max_chars = if width >= 1450. {
                9
            } else if tiny {
                6
            } else if width < 1520. {
                11
            } else {
                12
            };
            let n = s.chars().count();
            if n > max_chars {
                format!(
                    "{}…{}",
                    s.chars().take(max_chars - 5).collect::<String>(),
                    s.chars().skip(n - 4).collect::<String>()
                )
            } else {
                s.to_owned()
            }
        };
        let wide = width >= 1450.;
        let port_width = if wide { 97. } else { io };
        let ports = stack()
            .flex_none()
            .gap(px(2.))
            .child(
                pack()
                    .when(!wide, |b| {
                        b.child(button("refresh", "↻", false, |v| v.send(Action::Ports)))
                    })
                    .child(
                        tool(
                            cx,
                            "source",
                            target.map_or_else(
                                || {
                                    crate::i18n::message(
                                        "Вх.  {}",
                                        &[format_args!("{}", compact(&input))],
                                    )
                                },
                                |r| {
                                    if self.record_targets.len() > 1 {
                                        return crate::i18n::message(
                                            "● {} дор.",
                                            &[format_args!("{}", self.record_targets.len())],
                                        );
                                    }
                                    if r.midi_track {
                                        return format!("● MIDI · {}", compact(&r.name));
                                    }
                                    if r.inputs > 1 {
                                        return crate::i18n::message(
                                            "● {} вх. · {}",
                                            &[
                                                format_args!("{}", r.inputs),
                                                format_args!("{}", compact(&r.name)),
                                            ],
                                        );
                                    }
                                    let port = input.rsplit(':').next().unwrap_or(&input);
                                    format!("● {}", compact(&format!("{} · {}", r.name, port)))
                                },
                            ),
                            target.is_some(),
                            |v, w, _| {
                                let multi = v.record_targets.len() > 1
                                    || v.record_targets.first().is_some_and(|id| {
                                        v.state.as_ref().is_some_and(|s| {
                                            s.music
                                                .console
                                                .iter()
                                                .any(|r| &r.id == id && r.inputs > 1)
                                        })
                                    });
                                if multi {
                                    v.transport_ports(true, w.mouse_position())
                                } else {
                                    v.select_input()
                                }
                            },
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.transport_ports(true, e.position);
                                cx.notify()
                            }),
                        )
                        .h(px(25.))
                        .w(px(port_width))
                        .justify_start()
                        .pl_1()
                        .text_size(px(11.))
                        .truncate(),
                    ),
            )
            .child(
                pack()
                    .when(!wide, |b| {
                        b.child(button("save", "✓", false, |v| v.send(Action::Save)).h(px(24.)))
                    })
                    .child(
                        tool(
                            cx,
                            "output",
                            crate::i18n::message(
                                "Вых.  {}",
                                &[format_args!("{}", compact(&output))],
                            ),
                            false,
                            |v, _, _| v.select_output(),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|v, e: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                v.transport_ports(false, e.position);
                                cx.notify()
                            }),
                        )
                        .h(px(24.))
                        .w(px(port_width))
                        .justify_start()
                        .pl_1()
                        .text_size(px(11.))
                        .truncate(),
                    ),
            );
        let mut ports = Some(ports);
        let bpm = a.map_or(s.music.bpm, |a| a.bpm);
        let beat =
            stack()
                .gap(px(3.))
                .flex_none()
                .child(self.clock_face(cx, s, 0, clocks, tiny))
                .child(pack().child(field(format!("♩ = {bpm:.2}")).flex_1()).child(
                    field(format!("{} / {}", s.music.meter[0], s.music.meter[1])).w(px(55.)),
                ));
        let time = stack()
            .gap(px(3.))
            .flex_none()
            .child(self.clock_face(cx, s, 1, clocks, tiny))
            .child(
                field(if let Some(p) = t.fader_pass() {
                    format!("{} {}", if p.writing { "●" } else { "○" }, p.mode)
                } else if let Some(info) = a.filter(|i| rec && i.count_in_remaining > 0) {
                    crate::i18n::message(
                        "Счёт {:.1}",
                        &[format_args!(
                            "{:.1}",
                            info.count_in_remaining as f64 / f64::from(s.snap.session.rate)
                        )],
                    )
                } else if rec
                    && s.punch.is_some_and(|at| t.sample < at)
                    && a.is_some_and(|i| i.record_lead > 0)
                {
                    crate::tr("Предпуск").into()
                } else if let Some(info) = a.filter(|i| i.pass > 0) {
                    format!("REC ×{}", info.pass)
                } else if rec && t.recording {
                    "REC".into()
                } else if rec
                    && s.music.punch_out
                    && s.music
                        .punch_range
                        .as_ref()
                        .is_some_and(|m| t.sample >= m.end)
                {
                    crate::tr("Выход").into()
                } else if rec {
                    crate::tr("До входа").into()
                } else if let Some(info) = a.filter(|i| running && i.speed != 1.) {
                    format!("×{:.2}", info.speed)
                } else if running {
                    crate::tr("Пуск").into()
                } else if let Some(p) = &s.pending_fader {
                    format!("○ {}", p.mode)
                } else {
                    crate::tr("Стоп").into()
                })
                .w(px(clocks))
                .text_size(px(11.)),
            );
        let level = stack()
            .flex_none()
            .w(px(47.))
            .items_center()
            .gap(px(3.))
            .child(
                div().w(px(12.)).h(px(32.)).relative().bg(rgb(BLACK)).child(
                    div()
                        .absolute()
                        .bottom_0()
                        .w_full()
                        .h(px(((db.unwrap_or(-60.) + 60.) / 60.).clamp(0., 1.) * 32.))
                        .bg(rgb(if db.unwrap_or(-1.) > 0. { RED } else { GREEN })),
                ),
            )
            .child(
                label(
                    db.filter(|x| *x > -90.)
                        .map_or_else(|| "−∞".into(), |x| format!("{x:.1}")),
                    INK,
                )
                .text_size(px(11.)),
            );
        let tab = |key, text, page| {
            tool(cx, key, text, false, move |v, _, _| v.show(page))
                .w(px(if width >= 1450. { 62. } else { 72. }))
                .h(px(25.))
                .when(p.page == page, |b| b.border_2().border_color(rgb(0x53bc50)))
        };
        let tabs = stack()
            .flex_none()
            .gap(px(2.))
            .child(
                pack()
                    .child(tab("rec-page", crate::tr("Рекордер"), Page::Recorder))
                    .child(tab("editor-page", crate::tr("Редактор"), Page::Editor)),
            )
            .child(
                pack()
                    .child(tab("cues-page", crate::tr("Очередь"), Page::Cues))
                    .child(tab("mixer-page", crate::tr("Микшер"), Page::Mixer)),
            );
        let dock = stack()
            .flex_none()
            .gap(px(2.))
            .child(
                tool(cx, "split", "▤", p.page == Page::Split, move |v, _, _| {
                    v.show(if p.page == Page::Split {
                        Page::Editor
                    } else {
                        Page::Split
                    })
                })
                .h(px(25.))
                .w(px(28.)),
            )
            .child(
                tool(
                    cx,
                    "toggle-strip",
                    "◧",
                    if p.page == Page::Mixer {
                        p.routes
                    } else {
                        p.strip
                    },
                    |v, _, _| {
                        v.change(|p| {
                            if p.page == Page::Mixer {
                                p.routes = !p.routes
                            } else {
                                p.strip = !p.strip
                            }
                        })
                    },
                )
                .h(px(25.))
                .w(px(28.)),
            );
        row()
            .h(px(61.))
            .px(px(1.))
            .bg(rgb(BAR))
            .child(stack().flex_none().gap(px(2.)).child(controls).child(lower))
            .children(wide.then(|| self.punch_controls(cx, s)))
            .children(if wide { None } else { ports.take() })
            .child(beat)
            .child(time)
            .children(ports)
            .child(self.overview(cx, s, true))
            .child(level)
            .when(width >= 1450., |b| {
                let solo = s.music.console.iter().any(|r| r.solo);
                let peak = t
                    .analysis
                    .as_ref()
                    .is_some_and(|a| a.maxima.values().flatten().any(|v| *v >= 0.));
                let mut bank = stack().w(px(74.)).gap(px(1.)).flex_none();
                for (id, name, on, action) in [
                    ("cancel-solo", crate::tr("Соло"), solo, 11),
                    ("auto-input", crate::tr("Автовход"), s.music.auto_input, 9),
                    ("reset-peaks", crate::tr("Сброс пиков"), peak, 12),
                ] {
                    bank = bank.child(
                        tool(cx, id, name, on, move |v, _, _| v.transport_switch(action))
                            .h(px(17.))
                            .line_height(px(15.))
                            .text_size(px(9.5))
                            .px_0()
                            .w_full()
                            .when(on && action == 12, |el| el.bg(rgb(0xc43228))),
                    );
                }
                b.child(bank)
            })
            .child(dock)
            .child(tabs)
    }
    fn punch_controls(&self, cx: &Context<Self>, s: &State) -> Div {
        let handle = |key: &'static str, name: &'static str, active: bool| {
            tool(cx, key, name, active, move |v, _, _| {
                v.transport_action(key)
            })
            .h(px(25.))
            .w(px(52.))
            .px_0()
            .when(active, |b| b.bg(shade(0x641919, 0xb92727)))
            .when(s.music.punch_range.is_none(), |b| b.text_color(rgb(MUTED)))
        };
        let title = |name: &'static str| label(name, INK).w(px(43.)).flex_none().text_size(px(11.));
        let mode = match s.music.record_mode.as_str() {
            "layered" => crate::tr("С наложением ▾"),
            "sound_on_sound" => crate::tr("Смешивание ▾"),
            _ => crate::tr("Замена MIDI ▾"),
        };
        stack()
            .gap(px(2.))
            .flex_none()
            .w(px(154.))
            .child(
                pack()
                    .child(title(crate::tr("Врезка")))
                    .child(handle("in", crate::tr("Начало"), s.music.punch_in))
                    .child(handle("out", crate::tr("Конец"), s.music.punch_out)),
            )
            .child(
                pack().child(title(crate::tr("Запись"))).child(
                    tool(cx, "rec-mode", mode, false, |v, e, _| {
                        let route = v.record_targets.first().unwrap_or(&v.selected).clone();
                        if !route.is_empty() {
                            v.pick(patchbay::Picker::Take(route), e.mouse_position())
                        }
                    })
                    .w(px(106.))
                    .h(px(25.))
                    .px_0()
                    .text_size(px(11.)),
                ),
            )
    }
    pub(super) fn transport_switch(&mut self, action: usize) {
        let Some(s) = self.state.as_ref() else { return };
        match action {
            9 => self.send(Action::Music(
                json!({"op":"transport.auto_input","enabled":!s.music.auto_input}),
            )),
            11 => {
                if let Some(r) = s.music.console.iter().find(|r| r.solo && !r.safe) {
                    self.send(Action::Console(json!({"op":"console.switch","route":r.id,"control":"solo","enabled":false,"scope":"all","routes":[]})))
                }
            }
            12 => {
                if let Some(r) = s.music.console.first() {
                    self.send(Action::Console(
                        json!({"op":"console.meter_reset","route":r.id,"all":true}),
                    ))
                }
            }
            _ => {}
        }
    }
    pub(super) fn toolbar(&self, cx: &Context<Self>, s: &State, p: Layout, width: f32) -> Div {
        let mixer = p.page == Page::Mixer;
        let compact = width < 1320.;
        let mut bar = pack()
            .px(px(2.))
            .h(px(if mixer { 21. } else { 27. }))
            .bg(rgb(BAR))
            .overflow_hidden();
        if mixer {
            return bar
                .child(tool(
                    cx,
                    "strip-tab",
                    crate::tr("Список каналов"),
                    p.routes,
                    |v, _, _| v.change(|p| p.routes = !p.routes),
                ))
                .child(tool(
                    cx,
                    "devices-tab",
                    crate::tr("Цепочка"),
                    p.devices,
                    |v, _, _| v.toggle_devices(),
                ))
                .child(icon_btn(
                    cx,
                    "restore-strips",
                    Icon::Eye,
                    crate::tr("Показать все каналы"),
                    false,
                    Live::reveal_all,
                ));
        }
        let color = s
            .music
            .console
            .iter()
            .find(|r| r.id == self.selected)
            .map_or(0x5d5a59, mixer::color);
        let full = width >= 1400.;
        let anchor = std::rc::Rc::new(std::cell::Cell::new(point(px(112.), px(113.))));
        let writer = anchor.clone();
        bar = bar
            .child(
                pack()
                    .w(px(108.))
                    .flex_none()
                    .child(icon_btn(
                        cx,
                        "strip-tab",
                        Icon::Left,
                        crate::tr("Полоса редактора"),
                        p.strip,
                        |v| v.change(|p| p.strip = !p.strip),
                    ))
                    .child(
                        tool(
                            cx,
                            "strip-details",
                            crate::tr("Канал"),
                            false,
                            |v, _, _| v.toggle_devices(),
                        )
                        .flex_1()
                        .min_w_0()
                        .bg(shade(tint(color, 0xffffff, 75), tint(color, 0x151515, 80))),
                    )
                    .child(icon_btn(
                        cx,
                        "all-tracks",
                        Icon::Eye,
                        crate::tr("Показать все каналы"),
                        false,
                        Live::reveal_all,
                    )),
            )
            .child(
                tool(
                    cx,
                    "timeline-mode",
                    if p.lock_time {
                        crate::tr("Блок  ▾")
                    } else if p.ripple != workspace::Ripple::Off {
                        if full {
                            crate::tr("Со сдвигом ▾")
                        } else {
                            crate::tr("Сдвиг ▾")
                        }
                    } else {
                        crate::tr("Слайд  ▾")
                    },
                    p.lock_time || p.ripple != workspace::Ripple::Off,
                    move |v, _, _| v.mode_menu(false, anchor.get()),
                )
                .relative()
                .child(
                    canvas(move |b, _, _| writer.set(b.origin), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .w(px(if full { 86. } else { 62. })),
            )
            .when(full || p.ripple != workspace::Ripple::Off, |bar| {
                let left = std::rc::Rc::new(std::cell::Cell::new(point(px(200.), px(113.))));
                let writer = left.clone();
                bar.child(
                    tool(
                        cx,
                        "ripple-target",
                        format!("{} ▾", p.ripple.caption()),
                        p.ripple != workspace::Ripple::Off,
                        move |v, _, _| v.mode_menu(true, left.get()),
                    )
                    .relative()
                    .child(
                        canvas(move |b, _, _| writer.set(b.origin), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    )
                    .w(px(84.))
                    .px_0(),
                )
            })
            .child(
                tool(
                    cx,
                    "edit-point",
                    if p.edit_at_head {
                        if full {
                            crate::tr("Указатель воспр.")
                        } else {
                            crate::tr("Головка")
                        }
                    } else {
                        crate::tr("Мышь")
                    },
                    false,
                    |v, _, _| v.change(|p| p.edit_at_head = !p.edit_at_head),
                )
                .w(px(if full { 116. } else { 61. })),
            )
            .child(self.clip_modes(cx, full))
            .child(self.grid_tools(cx, s, p, width))
            .child(div().w(px(if compact { 4. } else { 18. })))
            .child(icon_btn(
                cx,
                "less-h",
                Icon::Shrink,
                crate::tr("Уменьшить высоту дорожек"),
                false,
                |v| {
                    v.change(|p| {
                        p.height = p.height.saturating_sub(22).max(56);
                        p.timing.heights = false;
                    })
                },
            ))
            .child(
                tool(
                    cx,
                    "default-h",
                    if p.timing.heights {
                        crate::tr("Авто").to_owned()
                    } else {
                        format!("{} px", p.height)
                    },
                    p.timing.heights,
                    |v, _, _| v.change(|p| p.timing.heights = !p.timing.heights),
                )
                .w(px(51.)),
            )
            .child(icon_btn(
                cx,
                "more-h",
                Icon::Expand,
                crate::tr("Увеличить высоту дорожек"),
                false,
                |v| {
                    v.change(|p| {
                        p.height = (p.height + 22).min(336);
                        p.timing.heights = false;
                    })
                },
            ))
            .when(width > 1100., |b| {
                b.child(
                    tool(
                        cx,
                        "wave",
                        crate::i18n::message("Волна ×{}", &[format_args!("{}", p.wave)]),
                        p.wave > 1,
                        |v, _, _| v.change(|p| p.wave = if p.wave == 8 { 1 } else { p.wave * 2 }),
                    )
                    .w(px(74.)),
                )
            })
            .child(tool(
                cx,
                "log-wave",
                crate::tr("Лог"),
                p.log_wave,
                |v, _, _| v.change(|p| p.log_wave = !p.log_wave),
            ))
            .child(tool(cx, "rms-wave", "RMS", p.rms, |v, _, _| {
                v.change(|p| p.rms = !p.rms)
            }))
            .child(div().flex_1())
            .when(p.page == Page::Split, |b| {
                b.child(tool(cx, "swap", "⇅", false, |v, _, _| {
                    v.change(|p| p.mixer_top = !p.mixer_top)
                }))
            })
            .child(icon_btn(
                cx,
                "r-panel",
                Icon::Right,
                crate::tr("Список регионов"),
                p.regions,
                |v| v.change(|p| p.regions = !p.regions),
            ))
            .child(icon_btn(
                cx,
                "devices-tab",
                Icon::Bottom,
                crate::tr("Цепочка устройств"),
                p.devices,
                Live::toggle_devices,
            ))
            .when(!s.music.clips.is_empty() && width > 1100., |b| {
                b.child(tool(
                    cx,
                    "piano-tab",
                    crate::tr("Ноты"),
                    false,
                    |v, _, _| v.show(Page::Piano),
                ))
            })
            .when(width > 1100., |b| {
                b.child(tool(
                    cx,
                    "v-panel",
                    crate::tr("Видео"),
                    p.video,
                    |v, _, _| v.change(|p| p.video = !p.video),
                ))
            })
            .child(icon_btn(
                cx,
                "follow-toggle",
                Icon::Follow,
                crate::tr("Включить или отключить слежение  F"),
                p.follow != Follow::Off,
                |v| {
                    v.change(|p| {
                        p.follow = if p.follow == Follow::Off {
                            Follow::Page
                        } else {
                            Follow::Off
                        }
                    })
                },
            ))
            .child(tool(
                cx,
                "follow",
                p.follow.label(),
                p.follow != Follow::Off,
                |v, _, _| v.change(|p| p.follow = p.follow.next()),
            ))
            .when(p.hide_summary, |b| b.child(self.zoom_cluster(cx, false)))
            .when(!p.hide_summary, |b| b.child(self.zoom_focus_picker(cx, p)));
        bar
    }
}
impl Render for Live {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame_start = Instant::now();
        self.editor_scale = w.scale_factor();
        for old in self.old_images.drain(..) {
            let _ = w.drop_image(old);
        }
        self.waves.begin(w);
        self.displays.begin();
        if let Some(s) = self.state.as_deref() {
            self.fx_waves.begin(s, self.views.current);
        }
        let width = f32::from(w.viewport_size().width);
        let height = f32::from(w.viewport_size().height);
        if self.dimensions != (width, height) {
            self.reset_modal();
        }
        self.dimensions = (width, height);
        if self.screens == 0 || self.factor != w.scale_factor() {
            self.screens = cx.displays().len();
        }
        self.summary_bounds.set(None);
        self.factor = w.scale_factor();
        let p = self.views.current.fitted(width, height);
        let editor = matches!(p.page, Page::Editor | Page::Split);
        let side = editor && (p.regions || (p.video && self.float.is_none()));
        self.refresh_browser();
        // Match GPUI 0.3 fixed lengths, rounded independently with half ties
        // toward zero. At 150% a five-point divider occupies seven pixels.
        let device = |n: f32| (n * self.factor - 0.5).ceil();
        let start_px = device(SIDE)
            + if p.strip {
                device(p.width as f32) + device(5.)
            } else {
                0.
            };
        let end_px = device(width)
            - if editor && p.vertical_summary {
                device(vertical_summary::WIDTH)
            } else {
                0.
            }
            - if side {
                device(p.side as f32) + device(5.)
            } else {
                0.
            };
        let left = start_px / self.factor;
        let available = (end_px - start_px) / self.factor;
        self.camera.base_span = (p.timing.samples_per_pixel != 0)
            .then(|| (end_px - start_px) as i64 * i64::from(p.timing.samples_per_pixel));
        let (start, span, animate) = self.state.as_ref().map_or((0, 1, false), |s| {
            let t = &s.snap.session.transport;
            let now = Instant::now();
            let end = if t.analysis.as_ref().is_some_and(|a| a.loop_play) {
                s.music
                    .cycle
                    .as_ref()
                    .map_or(t.sample, |m| m.end.saturating_sub(1))
            } else {
                s.snap.session.end
            };
            let (sample, advance) = if editor
                && !p.reduced
                && t.rolling
                && self.seeking.is_none()
                && !matches!(
                    self.gesture,
                    Some(Gesture::Scrub(_) | Gesture::Overview { seek: true, .. })
                ) {
                self.play_clock
                    .position(now, t.sample, s.snap.session.rate, end)
            } else {
                (t.sample, false)
            };
            self.display_sample = sample;
            if advance {
                w.request_animation_frame();
            }
            self.camera
                .update(p, sample, s.snap.session.end, t.rolling, now)
        });
        if animate {
            w.request_animation_frame();
        }
        let scale = Scale {
            dpi: self.factor,
            start,
            span,
            left,
            width: available.max(1.),
        };
        if self.advance_scrub(scale) {
            w.request_animation_frame();
        }
        let scale = Scale {
            start: self.camera.start,
            ..scale
        };
        self.last_timeline = Some(scale);
        let ruler = editor && p.ruler;
        self.update_video(w, cx, p, scale, ruler);
        let mut root = stack()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(BAR))
            .text_size(px(12.))
            .text_color(rgb(INK))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|v, k, w, cx| {
                if v.inline_plugin_key(k) {
                    cx.stop_propagation();
                    return;
                }
                v.key(k, w, cx);
                cx.notify()
            }))
            // GPUI 0.3 converts FileDrop to MouseMove *after* tracking
            // input modality. A drop immediately following a key press
            // would miss all hovered hitboxes. Re-deliver only that move,
            // outside the ongoing dispatch and while the drag still exists.
            .on_drag_move::<ExternalPaths>(|e, w, cx| {
                if w.last_input_was_keyboard() {
                    let motion = e.event.clone();
                    w.defer(cx, move |w, cx| {
                        if w.last_input_was_keyboard() && cx.has_active_drag() {
                            w.dispatch_event(PlatformInput::MouseMove(motion), cx);
                        }
                    })
                }
            })
            .on_mouse_move(cx.listener(|v, e: &MouseMoveEvent, _, cx| {
                v.pointer = Some(e.position);
                if v.screen_hold.is_some() && e.pressed_button != Some(MouseButton::Left) {
                    v.screen_hold = None;
                    cx.notify();
                }
                if v.shuttle.held() {
                    if e.dragging() {
                        v.move_shuttle(e.position.x);
                    } else {
                        v.end_shuttle();
                    }
                    cx.notify();
                    return;
                }
                if v.waves.leave(e.position) {
                    cx.notify();
                }
                if v.gesture.is_some() {
                    if e.dragging() || e.pressed_button == Some(MouseButton::Middle) {
                        v.frames.gesture(false);
                        v.drag(e.position, false)
                    } else {
                        v.cancel_drag()
                    }
                    cx.notify()
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, _, cx| {
                    v.modal_grab = None;
                    if v.screen_hold.take().is_some() || v.end_shuttle() {
                        cx.notify();
                        return;
                    }
                    if v.gesture.is_some() {
                        v.drag(e.position, true);
                        cx.notify()
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|v, e: &MouseUpEvent, _, cx| {
                    if matches!(
                        v.gesture,
                        Some(
                            Gesture::Clip(_)
                                | Gesture::Parameter(_)
                                | Gesture::RegionParameter(_)
                                | Gesture::MixScene
                        )
                    ) {
                        v.drag(e.position, true);
                        cx.notify()
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Middle,
                cx.listener(|v, _, _, cx| {
                    if matches!(
                        v.gesture,
                        Some(
                            Gesture::Clip(_)
                                | Gesture::Parameter(_)
                                | Gesture::RegionParameter(_)
                                | Gesture::MixScene
                        )
                    ) {
                        v.cancel_drag();
                        cx.notify()
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|v, e: &MouseUpEvent, _, cx| {
                    v.modal_grab = None;
                    if v.screen_hold.take().is_some() || v.end_shuttle() {
                        cx.notify();
                        return;
                    }
                    // An occluding floating insert window also counts as outside
                    // the root hitbox. Complete its gesture inside our viewport.
                    let in_view = e.position.x >= px(0.)
                        && e.position.y >= px(0.)
                        && e.position.x < px(v.dimensions.0)
                        && e.position.y < px(v.dimensions.1);
                    if matches!(v.gesture, Some(Gesture::Scrub(_)))
                        || (in_view && matches!(v.gesture, Some(Gesture::Inspector(_))))
                    {
                        v.drag(e.position, true);
                    } else {
                        v.cancel_drag();
                    }
                    cx.notify()
                }),
            )
            .child(
                if self.cinema()
                    && let Some(s) = self.state.as_ref()
                {
                    self.cinema_header(cx, s, width, p)
                } else {
                    self.chrome(cx, width)
                },
            );
        if let Some(s) = self.state.as_ref() {
            let cinema = self.cinema();
            let c = self.colors();
            root = root.child(if cinema {
                self.cinema_transport(cx, s, width, p)
            } else {
                self.transport(cx, s, width, p)
            });
            let tray = p.devices && (editor || p.page == Page::Mixer);
            let bottom = cinema && p.page == Page::Split && !p.mixer_top && !tray;
            let dock = cinema && tray && p.page == Page::Editor;
            let tall_side = (dock || bottom) && side;
            let cues = editor && p.cue_tools && p.timing.dialogue && s.cues.is_some();
            let clip_bar =
                editor && p.clip_tools && (self.edit.active(s) || self.edit.lane_range().is_some());
            let body = (height
                - if clip_bar { 28. } else { 0. }
                - if cinema {
                    cinema::TITLE + cinema::TRANSPORT
                } else if self.expanded_header {
                    110.
                } else {
                    89.
                }
                - if editor && !p.hide_summary {
                    p.summary_height as f32 + 3.
                } else {
                    24.
                }
                - if cinema && (editor || p.page == Page::Mixer && !(p.routes && p.list >= 204)) {
                    0.
                } else if p.page == Page::Mixer {
                    21.
                } else {
                    27.
                }
                - if tray { p.tray as f32 + 5. } else { 0. }
                - if cues { 36. } else { 0. })
            .max(1.);
            let mh = if p.page == Page::Split {
                p.dock as f32
            } else {
                body
            };
            let eh = if p.page == Page::Split {
                body - mh - 5.
            } else {
                body
            };
            let grouped = p.page == Page::Mixer && p.routes && p.list >= 204;
            if !cinema && (editor || (p.page == Page::Mixer && !grouped)) {
                root = if editor && p.regions {
                    root.child(
                        pack()
                            .w_full()
                            .h(px(27.))
                            .flex_none()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(self.toolbar(cx, s, p, width - p.side as f32 - 5.)),
                            )
                            .child(self.browser_bar(cx, p)),
                    )
                } else {
                    root.child(self.toolbar(cx, s, p, width))
                };
            }
            if cues && let Some(sheet) = &s.cues {
                root = root.child(self.cue_bar(cx, s, sheet));
            }
            let mixer = || {
                let mh = mh - if bottom { cinema::DOCK } else { 0. };
                div()
                    .flex()
                    .flex_none()
                    .h(px(mh + if grouped { 21. } else { 0. }))
                    .id("mixer")
                    .overflow_hidden()
                    .child(self.mixer(cx, s, p, mh))
            };
            let devices = || {
                let h = p.tray as f32 - if dock { cinema::DOCK } else { 0. };
                stack()
                    .flex_none()
                    .h(px(p.tray as f32))
                    .overflow_hidden()
                    .when(dock, |b| b.child(self.cinema_dock(cx, s, false)))
                    .child(self.devices(
                        cx,
                        s,
                        h,
                        if tall_side {
                            width - p.side as f32 - 5.
                        } else {
                            width
                        },
                    ))
            };
            if p.page == Page::Split && p.mixer_top {
                root = root.child(mixer()).child(self.divider(cx, Edge::Split));
            }
            root = match p.page {
                Page::Editor | Page::Split => {
                    let mut area = div().flex().flex_1().min_h_0().overflow_hidden();
                    if p.strip
                        && let Some(r) = self.selected_strip(s)
                    {
                        area = area
                            .child(div().flex().flex_none().id("inspector").child(self.strip(
                                cx,
                                s,
                                r,
                                p.width as f32,
                                eh,
                                false,
                            )))
                            .child(self.divider(cx, Edge::Width));
                    }
                    area = area.child(self.timeline(cx, s, scale, p.height as f32, ruler));
                    if side && !tall_side {
                        area = area
                            .child(self.divider(cx, Edge::Side))
                            .child(self.side_panel(cx, s, p, eh));
                    }
                    if tall_side {
                        let left = stack()
                            .flex_1()
                            .overflow_hidden()
                            .child(area)
                            .when(clip_bar, |b| {
                                b.child(self.clip_bar(cx, width - p.side as f32 - 5.))
                            })
                            .when(dock, |b| {
                                b.child(self.divider(cx, Edge::Tray)).child(devices())
                            })
                            .when(bottom, |b| {
                                b.child(self.divider(cx, Edge::Split))
                                    .child(self.cinema_dock(cx, s, true))
                                    .child(mixer())
                            });
                        root.child(
                            div()
                                .flex()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .child(left)
                                .child(self.divider(cx, Edge::Side))
                                .child(self.side_panel(
                                    cx,
                                    s,
                                    p,
                                    eh + if dock { p.tray as f32 } else { mh } + 5.,
                                )),
                        )
                    } else {
                        root.child(area)
                            .when(clip_bar, |b| b.child(self.clip_bar(cx, width)))
                    }
                }
                Page::Mixer => root.child(mixer()),
                Page::Piano => root
                    .child(self.music_bar(cx, s))
                    .child(self.piano(cx, s, w)),
                Page::Recorder => root.child(self.recorder(cx, s)),
                Page::Cues => root.child(self.cues_page(cx, s)),
            };
            if p.page == Page::Split && !p.mixer_top && !tall_side {
                root = root
                    .child(self.divider(cx, Edge::Split))
                    .when(bottom, |b| b.child(self.cinema_dock(cx, s, true)))
                    .child(mixer());
            }
            if tray && !tall_side {
                root = root.child(self.divider(cx, Edge::Tray)).child(devices());
            }
            if editor && !p.hide_summary {
                root = root.child(self.divider(cx, Edge::Summary));
            }
            if p.page == Page::Piano && !p.hide_summary {
                root = root.child(self.overview(cx, s, false).flex_none());
            }
            root = root.child(
                pack()
                    .px_1()
                    .h(px(if editor && !p.hide_summary {
                        p.summary_height as f32
                    } else if p.page == Page::Piano {
                        28.
                    } else {
                        24.
                    }))
                    .bg(rgb(if cinema { c.panel } else { 0x222325 }))
                    .when(cinema, |b| {
                        b.gap(px(7.))
                            .px_2()
                            .child(div().size(px(7.)).rounded_full().bg(rgb(if self.offline {
                                c.alert()
                            } else {
                                c.mint()
                            })))
                            .child(label(
                                if self.offline {
                                    crate::tr("Нет JACK")
                                } else {
                                    "JACK"
                                },
                                c.sub,
                            ))
                            .when(width >= 1090., |b| b.child(self.xrun_readout(cx, s, true)))
                            .when_some(self.host_audio_alert(true), |b, alert| b.child(alert))
                            .when(self.recorded > 0, |b| {
                                b.child(label(format!("REC  {}", self.recorded), c.alert()))
                            })
                            .child(
                                div()
                                    .w(px((width * 0.23).min(456.)))
                                    .flex()
                                    .min_w_0()
                                    .child(self.session_status(editor).text_color(rgb(
                                        if self.failed || self.offline {
                                            c.alert()
                                        } else {
                                            c.sub
                                        },
                                    ))),
                            )
                            .when(!p.hide_summary && p.page != Page::Piano, |b| {
                                b.child(self.overview(cx, s, false))
                            })
                            .when(p.hide_summary || p.page == Page::Piano, |b| {
                                b.child(div().flex_1())
                            })
                            .child(self.cinema_peak(s, width))
                    })
                    .when(!cinema && (!editor || p.hide_summary), |b| {
                        b.child(self.session_status(editor))
                            .when(p.page != Page::Piano && !p.hide_summary, |b| {
                                b.child(self.overview(cx, s, false))
                            })
                            .child(tool(
                                cx,
                                "copy-footer",
                                crate::tr("Путь копии"),
                                false,
                                |v, _, cx| v.copy_path(cx),
                            ))
                    })
                    .when(!cinema && editor && !p.hide_summary, |b| {
                        b.when(width < 1090., |b| {
                            b.child(div().w(px(200.)).flex().child(self.session_status(true)))
                        })
                        .when(
                            width >= 1090. && p.strip && self.selected_strip(s).is_some(),
                            |b| {
                                b.child(
                                    tool(
                                        cx,
                                        "copy-footer",
                                        crate::tr("Путь копии"),
                                        false,
                                        |v, _, cx| v.copy_path(cx),
                                    )
                                    .w(px(p.width as f32 - 1.)),
                                )
                            },
                        )
                        .child(self.overview(cx, s, false))
                        .child(self.zoom_cluster(cx, true))
                    })
                    .child(
                        label("◢", MUTED)
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, w, _| {
                                w.start_window_resize(ResizeEdge::BottomRight)
                            }),
                    ),
            );
        } else {
            root = root.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .child(label(self.status.clone(), GOLD)),
            );
        }
        let sample = self.frames.sample(
            frame_start,
            self.gesture.as_ref(),
            editor
                && self
                    .state
                    .as_ref()
                    .is_some_and(|s| s.snap.session.transport.rolling),
        );
        let _palette = dialog_style::enter(self.cinema().then(|| self.colors()));
        root.children(
            self.other_panels
                .iter()
                .chain(self.inspector.iter())
                .map(|p| p.window(self, cx)),
        )
        .when_some(self.menu, |b, i| b.child(self.popup(cx, i)))
        .when_some(
            self.review_panel.as_ref().zip(self.state.as_ref()),
            |b, (d, s)| b.child(d.draw(self, s, cx)),
        )
        .when_some(
            self.cue_text.as_ref().zip(self.state.as_ref()),
            |b, (d, s)| b.child(d.draw(self, s, cx)),
        )
        .when_some(
            self.version_dialog.as_ref().zip(self.state.as_ref()),
            |b, (d, s)| b.child(d.draw(self, s, cx)),
        )
        .when_some(self.import_dialog.as_ref(), |b, d| {
            b.child(d.draw(self, cx))
        })
        .when_some(self.session_dialog.as_ref(), |b, d| {
            b.child(d.draw(self, cx))
        })
        .when_some(
            self.settings.as_ref().zip(self.state.as_ref()),
            |b, (d, s)| b.child(d.draw(self, s, cx)),
        )
        .when_some(self.preferences, |b, i| {
            b.child(self.preferences_view(i, cx))
        })
        .when_some(self.floating.as_ref(), |b, f| {
            b.child(self.timing_popup(cx, f))
        })
        .when_some(self.channels.as_ref(), |b, d| b.child(d.render(self, cx)))
        .when_some(self.duplicate.as_ref(), |b, d| b.child(d.render(self, cx)))
        .when_some(self.removing.as_ref(), |b, d| b.child(d.render(self, cx)))
        .when_some(
            self.export_dialog.as_ref().zip(self.state.as_ref()),
            |b, (d, s)| b.child(d.render(self, cx, s)),
        )
        .when_some(
            self.manager.as_ref().zip(self.state.as_ref()),
            |b, (m, s)| b.child(m.draw(self, s, cx)),
        )
        .when_some(
            self.chain_queue.as_ref().zip(self.state.as_ref()),
            |b, (q, s)| b.child(q.draw(self, s, cx)),
        )
        .when(
            !w.is_maximized() && !w.is_fullscreen(),
            crate::ui::resize_edges,
        )
        .when(self.installer.open, |b| b.child(self.installer_view(cx)))
        .children(sample)
    }
}
