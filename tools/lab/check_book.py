#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check language pairs and the offline index without installing a Markdown renderer."""
import re
from urllib.parse import unquote
from book import ROOT, CHAPTERS, DOCS, read_table


def require(condition, label):
    if not condition:
        raise SystemExit(f'Handbook error: {label}')


def verify_tables():
    # Keep the original CSV schema and dependency graph used by verify.py.
    matrix = {}
    for stem, fixed in [('parity', (0, 1, 9)), ('backlog', (0, 1, 2, 4, 8, 9, 10))]:
        ru = read_table(stem + '.csv')
        en = read_table(stem + '.en.csv')
        require(len(ru) == len(en), stem + ' row count')
        for original, row in zip(ru, en):
            require(len(row) == len(original) and all(original[i] == row[i] for i in fixed),
                    stem + ' ' + original[0] + ' identifiers, sources or dependencies')
            if stem == 'parity':
                matrix[row[0]] = [row[3], row[7], row[8]]
            elif row[4]:
                require(matrix.get(row[4]) == row[5:8], row[0] + ' does not match the feature matrix')


def verify_chapters():
    book = (ROOT / 'index.html').read_text(encoding='utf-8')
    require('<html lang="en">' in book, 'default language')
    # Both languages use the same local captures made with --documentation.
    # An archived GitHub link is not an offline image.
    for src in re.findall(r'<img\b[^>]*\bsrc="([^"]+)"', book):
        require(re.fullmatch(r'docs/screens/[a-z0-9_-]+\.png', src) and
                (ROOT / src).is_file(), f'expected English offline screenshot: {src}')
    pairs = {ROOT / path: slug for _, _, group in CHAPTERS for slug, _, _, path in group}
    for base in (ROOT / 'docs', ROOT / DOCS):
        for path in base.rglob('*.md'):
            require(path.with_name(path.name.replace('.ru.md', '.md')) in pairs, str(path))
    for canonical, slug in pairs.items():
        localized = canonical.with_suffix('.ru.md')
        for source, target, key in [(canonical, localized, slug), (localized, canonical, 'ru/' + slug)]:
            text = source.read_text(encoding='utf-8')
            switch = [line for line in text.splitlines() if '<!-- languages -->' in line]
            require(len(switch) == 1 and f']({target.name})' in switch[0], f'{source} language link')
            require(book.count(f'<template id="p-{key}">') == 1, key + ' missing or duplicated')
            text = re.sub(r"`{3}.*?`{3}|`[^`\n]*`", "", text, flags=re.S)
            for link in re.findall(r'\]\(([^#\s:()]+)(?:#[^)]*)?\)', text):
                path = (source.parent / unquote(link)).resolve()
                require(path.is_relative_to(ROOT) and path.exists(), f'{source} links to {link}')
                if path == target:
                    continue
                if source == localized:
                    require(path not in pairs, f'{source} points to English {link}')
                else:
                    require(not path.name.endswith('.ru.md'), f'{source} points to Russian {link}')
    print(f'{len(pairs)} English/Russian pairs, offline chapters and register links verified')


if __name__ == '__main__':
    verify_tables()
    verify_chapters()
