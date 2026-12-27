#!/usr/bin/env python3
"""Build a static, searchable Russian handbook from this checkout."""
# SPDX-License-Identifier: GPL-3.0-or-later
import csv
from html import escape, unescape
import json
from pathlib import Path
import re
import subprocess
from urllib.parse import unquote, urlsplit

root = Path(__file__).resolve().parents[2]
version = (root/'VERSION').read_text().strip()
docs = 'rust-daw/docs/'
chapters = [
    ('В студии', [
        ('start','Radour '+version,'README.md'),
        ('release','Изменения версии',f'docs/release/{version}.md'),
        ('quick','Первая сессия','docs/START.md'),
        ('legacy','Архив DAW Lab','HANDBOOK.md'),
        ('checked','Что проверено','doc/lab/verification.md'),
        ('hosts','Плагины и Wine','doc/lab/distribution.md'),
        ('monitor','Видеомонитор','tools/lab/monitor/README.md'),
        ('mcp','MCP для Ardour','libs/surfaces/mcp_http/README.md'),
    ]),
    ('Разработка', [
        ('roadmap','Дорожная карта','ROADMAP.md'),
        ('linux','Сборка Linux','doc/lab/build-linux.md'),
        ('credit','Авторы','CREDITS.md'),
        ('progress-log','Журнал разработки','doc/lab/progress.md'),
        ('steps','План и приёмка','doc/lab/plan.md'),
        ('stop','Пауза после записи','doc/lab/performance.md'),
        ('pending','Прототип сохранения','doc/lab/pending-prototype.md'),
        ('stop-phases','Этапы сохранения','doc/lab/stop-ui.md'),
        ('spec','Спецификация',docs+'spec.md'),
        ('audit','Аудит архитектуры',docs+'architecture-audit.md'),
        ('ideas','11 идей для Ardour',docs+'ardour-today.md'),
        ('web','Браузер и сеть','doc/lab/web.md'),
        ('collab','Совместная работа',docs+'collab.md'),
    ]),
    ('Перенос на Rust', [
        ('jobs','Задачи команды',None),
        ('matrix','Матрица функций',None),
        ('client','Клиент GPUI','rust-daw/README.md'),
        ('tests','Проверки клиента',docs+'verification.md'),
        ('schedule','Сроки и этапы',docs+'plan.md'),
        ('progress','Оценка прототипа',docs+'parity.md'),
        ('lua','Lua и MCP клиента',docs+'control.md'),
        ('api','Модель команд',docs+'automation-api.md'),
        ('fader','Шкала фейдера',docs+'port.md'),
        ('pins','Карты пинов',docs+'pins.md'),
        ('cache','Хост и кэш',docs+'plugin-host-cache.md'),
        ('video','FilmCraft',docs+'video.md'),
        ('fork','История форка',docs+'fork.md'),
        ('heritage','Происхождение',docs+'heritage.md'),
    ])
]
routes = {root/path:'#'+slug for _, items in chapters for slug, _, path in items if path}
routes.update({root/docs/'backlog.csv':'#jobs', root/docs/'parity.csv':'#matrix'})
bad = set()

def chapter(path):
    source = root/path
    content = subprocess.check_output(['cmark-gfm','--extension','table',str(source)],text=True)
    def replace(m):
        url = urlsplit(unescape(m[2]))
        if url.scheme or url.netloc or not url.path:
            return m[0]
        dest = (source.parent/unquote(url.path)).resolve()
        name = str(dest.relative_to(root))
        if not dest.exists():
            bad.add((path,name))
        link = routes.get(dest, name+('#'+url.fragment if url.fragment else ''))
        return f'{m[1]}="{escape(link,quote=True)}"'
    content = re.sub(r'(src|href)="([^"]+)"',replace,content)
    return content.replace('<table>', '<div class="scroll"><table>').replace('</table>', '</table></div>')

def read_table(name):
    with (root/docs/name).open(encoding='utf-8-sig',newline='') as stream:
        return list(csv.reader(stream))[1:]

nav = []
pages = []
for title,items in chapters:
    nav.append('<h2>'+title+'</h2>')
    for slug, label, path in items:
        nav.append(f'<a href="#{slug}">{label}</a>')
        if path:
            pages.append(f'<template id="p-{slug}">'+chapter(path)+'</template>')
if bad:
    raise SystemExit('Broken links: '+str(sorted(bad)))
data=json.dumps(dict(matrix=read_table('parity.csv'), jobs=read_table('backlog.csv')), ensure_ascii=False, separators=(',',':')).replace('<',r'\u003c')
template=Path(__file__).with_name('book.html').read_text(encoding='utf-8')
output=root/'index.html'
html=template.replace('%%NAV%%',''.join(nav)).replace('%%PAGES%%','\n'.join(pages)).replace('%%DATA%%',data)
output.write_text(html,encoding='utf-8')
print(output,sum(len(items) for _, items in chapters),'chapters',output.stat().st_size,'bytes')
