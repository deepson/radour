#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the embedded GPUI catalogs before publishing a source archive."""
import json
from pathlib import Path
import re

DESKTOP = Path(__file__).resolve().parents[2] / "rust-daw/crates/desktop"
SRC = DESKTOP / "src"
CALL = re.compile(r'crate::(?:tr|i18n::message)\(\s*("(?:\\.|[^"\\])*")')
FIELD = re.compile(r"{[^{}]*}")
# Modifiers and function keys are identifiers even when the prose changes.
KEY = re.compile(r"(?<!\w)(?:(?:Ctrl\+|Alt\+|Shift\+|Super\+)+(?:[A-Za-z0-9/]+)?|F\d\d?)")
NUMBER = re.compile(r"[0-9]+")


def check(ok, reason):
    if not ok:
        raise SystemExit(f"GPUI localization: {reason}")


def unique(pairs):
    out = {}
    for key, value in pairs:
        check(key not in out, f"duplicate key {key!r}")
        check(isinstance(value, str) and value.strip(), f"empty or invalid value for {key!r}")
        check(not re.search(r"[\x00-\x09\x0b-\x1f\u202a-\u202e\ufffd]", value),
              f"invalid character in {key!r}")
        out[key] = value
    return out


def main():
    registry = (SRC / "i18n.rs").read_text(encoding="utf-8")
    codes = re.findall(r'catalog!\(\s*"([a-z]+)"', registry)
    check(len(codes) == len(set(codes)), "duplicate language code")
    catalogs = {p.stem: json.loads(p.read_text(encoding="utf-8"), object_pairs_hook=unique)
                for p in (DESKTOP / "locales").glob("*.json")}
    check(set(codes) == catalogs.keys() and "en" in catalogs, "registry differs from catalogs")
    base = catalogs["en"]
    # Also catch missing keys before compiling, including calls inside macros.
    for path in SRC.rglob("*.rs"):
        if path.name == "i18n.rs":
            continue
        for quoted in CALL.findall(path.read_text(encoding="utf-8")):
            literal = json.loads(quoted)
            check(literal in base, f"{path.name} has no translation for {literal!r}")
    for lang, catalog in catalogs.items():
        check(base.keys() == catalog.keys(),
              f"{lang} has different keys {sorted(base.keys() ^ catalog.keys())[:5]}")
        for key, text in catalog.items():
            reference = base[key]
            check(FIELD.findall(key) == FIELD.findall(text)
                  and key.count("{") == text.count("{") and key.count("}") == text.count("}"),
                  f"{lang} changed fields in {key!r}")
            check(NUMBER.findall(text) == NUMBER.findall(reference)
                  and KEY.findall(text) == KEY.findall(reference),
                  f"{lang} changed numbers or shortcuts in {key!r}")
    print(f"PASS GPUI localization, {len(codes)} catalogs of {len(base)} strings plus Russian")


if __name__ == "__main__":
    main()
