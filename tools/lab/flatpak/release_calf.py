# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate the portable Calf bundle and its corresponding local source materials."""

import hashlib
import json
import re
import tarfile

from eq10q import output, regular, require, unique

RECIPE = "share/dawlab/licenses/calf/recipe/"
BASE = "lib/lv2/calf.lv2/"
BANKS = {"Crackle", "Crinkle", "Hum", "Motor", "Noise", "Rumble", "Static"}
COPIES = {"AUTHORS", "COPYING", "COPYING.GPL", "COPYING.ASSETS", "calf-resources.json"}


def check_calf(root, calf, files, bundle=None):
    """Check original inventory paths even when the extension relocates lib/lv2 to lv2."""
    if bundle is None:
        bundle = root / BASE
    resources = calf["resources"]
    require(calf["source_included"] is True and calf["source"] == RECIPE + "source.tar.gz"
            and calf["recipe"] == RECIPE + "README.txt" and not calf["materialized_links"]
            and calf["asset_license"] == "CC-BY-SA-4.0" and calf["asset_credit"]
            and resources["data"] == BASE + "resources" and resources["compiled_data_root"] is None
            and resources["compiled_soundfonts"] == [] and resources["soundfont_prefix"] == "urn:dawlab:calf-sf2:",
            "Нужен переносимый Calf")
    manifest = json.loads(regular(root, RECIPE + "calf-resources.json").read_bytes(), object_pairs_hook=unique)
    require(manifest["schema"] == 1 and manifest["bundle"] == "LV2/calf.lv2"
            and manifest["files"] == {p[len(BASE):]: v for p, v in files.items() if p.startswith(BASE)}
            and manifest["asset_credit"] == calf["asset_credit"] and manifest["compiled_soundfonts"] == []
            and manifest["plugins"] == calf["plugins"] and manifest["soundfont_prefix"] == resources["soundfont_prefix"],
            "Ресурсы Calf расходятся с описью")
    require({p for p in manifest["files"] if p.endswith(".sf2")} ==
            {"resources/sf2/" + name + ".sf2" for name in BANKS}, "Неполный комплект SoundFont")
    binary = regular(bundle, "calf.so").read_bytes()
    require(b"/usr/share/calf" not in binary and b"resources/sf2/" in binary, "Непереносимый путь Calf")
    members = calf["source_members"]
    names = set(manifest["source"]) | {"calf-resources.json", "upgrade_calf.py"}
    require(all(members["source/" + name] == files[RECIPE + name] for name in COPIES)
            and all(members["source/" + name] == info for name, info in manifest["source"].items())
            and set(members) == {"source/" + name for name in names}
            and {"calf_resources.patch", "calf_resources.py"} <= manifest["source"].keys()
            and any(re.fullmatch(r"calf-[0-9.]+\.tar\.gz", n) for n in manifest["source"]),
            "Неполный состав исходников Calf")
    # Never extract or execute source files. Verify even the entries not shipped separately.
    seen = set()
    with tarfile.open(regular(root, calf["source"]), "r:gz") as archive:
        for member in archive:
            require(member.isfile() and re.fullmatch(r"source/[A-Za-z0-9][A-Za-z0-9._+-]*", member.name)
                    and member.name not in seen and member.name in members, "Неизвестный объект в архиве Calf")
            seen.add(member.name)
            expected = members[member.name]
            require(member.size == expected["size"]
                    and hashlib.file_digest(archive.extractfile(member), "sha256").hexdigest() == expected["sha256"],
                    "Не совпадают исходники Calf")
    require(seen == set(members), "Не все исходные файлы Calf")


def calf_files(bundle, meta):
    """Check DSP and preset links after relocation, without loading the shared object."""
    base = bundle.as_uri() + "/"
    prefix = "http://calf.sourceforge.net/plugins/"
    core = "http://lv2plug.in/ns/lv2core#"
    see = "http://www.w3.org/2000/01/rdf-schema#seeAlso"
    kind = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type"
    preset = "http://lv2plug.in/ns/ext/presets#Preset"
    mapping, expected, actual = {}, set(), set()
    require(set(meta["binaries"]) == {"calf.so"} and not meta["interfaces"], "Неверная библиотека Calf")
    for uri in meta["plugins"]:
        key = uri.removeprefix(prefix)
        require(uri.startswith(prefix) and re.fullmatch("[A-Za-z0-9_]+", key), "Неверный URI Calf")
        mapping[uri] = {"binary": "calf.so", "ttl": key + ".ttl"}
        regular(bundle, key + ".ttl")
        expected.update({(uri, kind, core + "Plugin"), (uri, core + "binary", base + "calf.so"),
                         (uri, see, base + key + ".ttl")})
    applies = {}
    for ttl in sorted(bundle.glob("*.ttl")):
        triples = output("serdi", "-i", "turtle", "-o", "ntriples", ttl, base)
        for line in triples.splitlines():
            if not any(t in line for t in ("<file:", "#binary>", "#seeAlso>", "#ui>")):
                if ttl.name != "manifest.ttl" or not any(t in line for t in ("#Plugin>", "#Preset>", "#appliesTo>")):
                    continue
            match = re.fullmatch(r"<([^>]+)> <([^>]+)> <([^>]+)> \.", line)
            require(ttl.name == "manifest.ttl" and match, f"Неверная ссылка Calf в {ttl.name}")
            subject, prop, target = match.groups()
            if prop == core + "appliesTo":
                require(subject not in applies and target in mapping, "Неверный адрес пресета Calf")
                applies[subject] = target
            else:
                actual.add(match.groups())
    require(set(applies) == set(meta["presets"]), "Опись пресетов Calf")
    for uri, plugin in applies.items():
        name = "presets-" + mapping[plugin]["ttl"]
        regular(bundle, name)
        expected.update({(uri, kind, preset), (uri, see, base + name), (plugin, see, base + name)})
    require(actual == expected, "Манифест Calf не совпадает с описью")
    return mapping
