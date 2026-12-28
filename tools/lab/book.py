#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Build a self-contained English/Russian manual using the local GFM renderer."""
import argparse
import csv
from html import escape, unescape
import json
from pathlib import Path
import re
import subprocess
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[2]
VERSION = (ROOT / 'VERSION').read_text(encoding='utf-8').strip()
DOCS = 'rust-daw/docs/'

# Stable slugs keep bookmarks usable across languages and releases.
CHAPTERS = [
    ('In the studio', 'В студии', [
        ('start', f'Radour {VERSION}', f'Radour {VERSION}', 'README.md'),
        ('guide', 'Documentation', 'Документация', 'docs/README.md'),
        ('install', 'Install Radour', 'Установка Radour', 'docs/INSTALL.md'),
        ('quick', 'First session', 'Первая сессия', 'docs/START.md'),
        ('live', 'Recording', 'Запись', 'doc/lab/lanes/gpui-live.md'),
        ('music', 'Music and MIDI', 'Музыка и MIDI', 'doc/lab/lanes/gpui-music.md'),
        ('picture', 'Picture in the editor', 'Видео в редакторе', 'doc/lab/lanes/gpui-video.md'),
        ('workflows', 'Studio workflows', 'Практика в студии', 'docs/WORKFLOWS.md'),
        ('routing', 'Routing', 'Коммутация', 'docs/ROUTING.md'),
        ('pins', 'Plug-in pin maps', 'Карты пинов', DOCS + 'pins.md'),
        ('fader', 'Fader scale', 'Шкала фейдера', DOCS + 'port.md'),
        ('passes', 'Recording takes', 'Дубли записи', DOCS + 'passes.md'),
        ('import', 'Audio import', 'Импорт звука', DOCS + 'media-import.md'),
        ('export', 'Rendering and loudness', 'Экспорт и громкость', DOCS + 'playlist-render.md'),
        ('review', 'Review', 'Замечания', DOCS + 'review.md'),
        ('video', 'Video and FilmCraft', 'Видео и FilmCraft', DOCS + 'video.md'),
    ]),
    ('Development', 'Разработка', [
        ('linux', 'Building on Linux', 'Сборка Linux', 'doc/lab/build-linux.md'),
        ('roadmap', 'Roadmap', 'Дорожная карта', 'ROADMAP.md'),
        ('next', 'Parallel milestones', 'Параллельные этапы', 'doc/lab/next-three.md'),
        ('team', 'Team workflow', 'Работа команды', 'doc/lab/team.md'),
        ('architecture', 'Architecture', 'Архитектура', 'docs/ARCHITECTURE.md'),
        ('audit', 'Architecture audit', 'Аудит архитектуры', 'rust-daw/docs/architecture-audit.md'),
        ('ideas', 'Eleven ideas for Ardour', '11 идей для Ardour', 'rust-daw/docs/ardour-today.md'),
        ('contributing', 'Contributing', 'Правила проекта', 'AGENTS.md'),
        ('client', 'GPUI client', 'Клиент GPUI', 'rust-daw/README.md'),
        ('spec', 'Specification', 'Спецификация', DOCS + 'spec.md'),
        ('schedule', 'Schedule and stages', 'Сроки и этапы', 'rust-daw/docs/plan.md'),
        ('progress', 'Parity assessment', 'Оценка прототипа', 'rust-daw/docs/parity.md'),
        ('api', 'Command model', 'Модель команд', DOCS + 'automation-api.md'),
        ('lua', 'Lua and MCP', 'Lua и MCP клиента', DOCS + 'control.md'),
        ('cache', 'Plug-in host and cache', 'Хост и кэш', DOCS + 'plugin-host-cache.md'),
        ('tests', 'Client checks', 'Проверки клиента', DOCS + 'verification.md'),
        ('server', 'Self-hosting design', 'Проект сервера', DOCS + 'self-hosting.md'),
        ('collab', 'Collaboration design', 'Совместная работа', DOCS + 'collab.md'),
        ('releasing', 'Release process', 'Подготовка выпуска', 'docs/RELEASING.md'),
    ]),
    ('Releases and credits', 'Выпуски и авторы', [
        ('release', f'Changes in {VERSION}', f'Изменения {VERSION}', f'docs/release/{VERSION}.md'),
        ('v041', 'Release 0.4.1', 'Выпуск 0.4.1', 'docs/release/0.4.1.md'),
        ('v04', 'Release 0.4', 'Выпуск 0.4', 'docs/release/0.4.md'),
        ('v03', 'Release 0.3', 'Выпуск 0.3', 'docs/release/0.3.md'),
        ('v02', 'Release 0.2', 'Выпуск 0.2', 'docs/release/0.2.md'),
        ('v01', 'Release 0.1', 'Выпуск 0.1', 'docs/release/0.1.md'),
        ('credit', 'Credits', 'Авторы', 'CREDITS.md'),
        ('licenses', 'Licensing', 'Лицензии', 'LICENSES/README.md'),
        ('fork', 'Fork history', 'История форка', DOCS + 'fork.md'),
        ('heritage', 'Code origins', 'Происхождение кода', DOCS + 'heritage.md'),
        ('legacy', 'DAW Lab archive', 'Архив DAW Lab', 'HANDBOOK.md'),
    ]),
]

# Retain the original research archive. These sources
# have no English counterpart. They remain addressable by their old fragments.
ARCHIVE = [
    ('checked', 'Что проверено', 'doc/lab/verification.md'),
    ('hosts', 'Плагины и Wine', 'doc/lab/distribution.md'),
    ('monitor', 'Видеомонитор', 'tools/lab/monitor/README.md'),
    ('mcp', 'MCP для Ardour', 'libs/surfaces/mcp_http/README.md'),
    ('progress-log', 'Журнал разработки', 'doc/lab/progress.md'),
    ('steps', 'План и приёмка', 'doc/lab/plan.md'),
    ('stop', 'Пауза после записи', 'doc/lab/performance.md'),
    ('pending', 'Прототип сохранения', 'doc/lab/pending-prototype.md'),
    ('stop-phases', 'Этапы сохранения', 'doc/lab/stop-ui.md'),
    ('web', 'Браузер и сеть', 'doc/lab/web.md'),
]


def read_table(name):
    with (ROOT / DOCS / name).open(encoding='utf-8-sig', newline='') as stream:
        return list(csv.reader(stream))[1:]


def chapter(source, routes):
    markdown = source.read_text(encoding='utf-8')
    # The handbook header provides its own language switch.
    markdown = re.sub(r'^.*<!-- languages -->$', '', markdown, flags=re.M)
    # Keep explicit scenario anchors without allowing arbitrary raw HTML.
    markdown = re.sub(r'<a id="([a-z0-9-]+)"></a>', r'RADOURANCHOR(\1)', markdown)
    content = subprocess.check_output(
        ['cmark-gfm', '--extension', 'table'], input=markdown, encoding='utf-8')

    page = routes[str(source.relative_to(ROOT))]
    content = re.sub(r'RADOURANCHOR\(([a-z0-9-]+)\)', r'<span id="s-\1"></span>', content)

    def heading(match):
        level, title = match.groups()
        text = unescape(re.sub(r'<[^>]+>', '', title))
        slug = re.sub(r'[^\w -]', '', text.lower()).replace(' ', '-')
        return f'<h{level} id="s-{escape(slug)}">{title}</h{level}>'

    content = re.sub(r'<h([1-6])>(.*?)</h\1>', heading, content)

    def replace(match):
        url = urlsplit(unescape(match[2]))
        if url.scheme or url.netloc:
            return match[0]
        if not url.path:
            return f'{match[1]}="#{page}/{escape(url.fragment, quote=True)}"'
        dest = (source.parent / unquote(url.path)).resolve()
        name = str(dest.relative_to(ROOT))
        if not dest.exists():
            raise SystemExit(f'Broken link in {source.relative_to(ROOT)} to {name}')
        if name == 'index.html':
            target = '#' + (url.fragment or 'start')
        elif name in routes:
            target = '#' + routes[name] + ('/' + url.fragment if url.fragment else '')
        else:
            target = name + ('#' + url.fragment if url.fragment else '')
        return f'{match[1]}="{escape(target, quote=True)}"'

    content = re.sub(r'(src|href)="([^"]+)"', replace, content)
    return content.replace('<table>', '<div class="scroll"><table>').replace('</table>', '</table></div>')


def build():
    nav, pages = [], {}
    routes = {DOCS + 'backlog.csv': 'ru/jobs', DOCS + 'parity.csv': 'ru/matrix'}
    routes.update({DOCS + 'backlog.en.csv': 'jobs', DOCS + 'parity.en.csv': 'matrix'})
    for ru in (False, True):
        language, prefix = ('ru', 'ru/') if ru else ('en', '')
        nav.append(f'<nav lang="{language}"' + (' hidden' if ru else '') + '>')
        for english, russian, entries in CHAPTERS:
            nav.append('<h2>' + escape(russian if ru else english) + '</h2>')
            for slug, en, label, name in entries:
                key = prefix + slug
                if ru:
                    name = name.removesuffix('.md') + '.ru.md'
                if name in routes or key in pages:
                    raise SystemExit(f'Duplicate manual entry {key} {name}')
                nav.append(f'<a href="#{key}">{escape(label if ru else en)}</a>')
                routes[name] = key
                pages[key] = name
        nav.append('<h2>' + ('Реестры' if ru else 'Registers') + '</h2>')
        for key, en, label in [('jobs', 'Team backlog', 'Задачи команды'),
                               ('matrix', 'Feature matrix', 'Матрица функций')]:
            nav.append(f'<a href="#{prefix}{key}">{label if ru else en}</a>')
        if ru:
            nav.append('<h2>Инженерный архив</h2>')
            for slug, title, name in ARCHIVE:
                nav.append(f'<a href="#ru/{slug}">{escape(title)}</a>')
                if name:
                    routes[name] = f'ru/{slug}'
                    pages['ru/' + slug] = name
        else:
            nav.append('<h2>Reference archive</h2><a href="#ru/checked" hreflang="ru">Engineering notes (RU)</a>')
        nav.append('</nav>')

    archive_routes = {name: routes.get(name.removesuffix('.md') + '.ru.md', route)
                      for name, route in routes.items()}
    templates = []
    for key, name in pages.items():
        links = archive_routes if key.startswith('ru/') else routes
        templates.append(f'<template id="p-{key}">{chapter(ROOT / name, links)}</template>')
    data = dict(en=dict(matrix=read_table('parity.en.csv'), jobs=read_table('backlog.en.csv')),
                ru=dict(matrix=read_table('parity.csv'), jobs=read_table('backlog.csv')),
                archive=[slug for slug, _, _ in ARCHIVE])
    # Insert user-facing Markdown last so placeholder strings inside it stay literal.
    html = Path(__file__).with_name('book.html').read_text(encoding='utf-8')
    payload = json.dumps(data, ensure_ascii=False, separators=(',', ':')).replace('<', r'\u003c')
    return html.replace('%%NAV%%', ''.join(nav)).replace('%%DATA%%', payload).replace(
        '%%PAGES%%', '\n'.join(templates))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--check', action='store_true', help='fail on a stale manual without writing it')
    args = parser.parse_args()
    output = ROOT / 'index.html'
    book = build().encode('utf-8')
    if args.check:
        if not output.is_file() or output.read_bytes() != book:
            raise SystemExit('Run python3 tools/lab/book.py and commit index.html')
    else:
        output.write_bytes(book)
    print(output, len(book), 'bytes')
