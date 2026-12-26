# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the editor's dubbing and follow actions without a build or a profile.

Run on the source tree to be shipped. --integrated additionally requires
the new gain dialog and both follow cancellation connections. Checks are
static and target the direct registrations in Editor::register_actions.
"""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import re
import subprocess
import sys
import xml.etree.ElementTree as ET

ROOT = Path(__file__).resolve().parents[2]
GTK = ROOT / "gtk2_ardour"
FOLLOW = "toggle-smooth-follow"


def load(gtk=GTK):
    # Use the same generator as gtk2_ardour/wscript, including fixed .bindings.
    xml = subprocess.check_output([
        sys.executable, "-B", str(ROOT / "tools/fmt-bindings.py"), "--platform", "linux",
        "--winkey", "Win", "--accelmap", "1", str(gtk / "ardour.keys.in")])
    return dict(keys=ET.fromstring(xml), menus=ET.parse(gtk / "ardour.menus.in").getroot(),
                actions=(gtk / "editor_actions.cc").read_text(),
                header=(gtk / "editor.h").read_text(), editor=(gtk / "editor.cc").read_text(),
                gain=(gtk / "editor_dub_gain.cc").read_text())


def chord(key):
    # KeyboardKey::make_key ignores modifier order and folds single letters.
    *mods, key = key.split("-")
    key = {"Prior": "Page_Up", "Next": "Page_Down"}.get(key, key)
    return frozenset(mods), key.lower() if len(key) == 1 else key


def check(keys, menus, actions, header, editor, gain, integrated=False):
    errors = []
    actions = re.sub(r"/\*.*?\*/|//[^\n]*", "", actions, flags=re.S)
    body = re.search(r"\bEditor::register_actions\s*\(\s*\)\s*\{(.*?)^\}", actions, re.M | re.S)
    if not body:
        return ["Editor::register_actions definition missing"]
    compact = re.sub(r"\s+", "", body[1])
    dialog = integrated or '"dub-gain"' in actions or menus.find(".//menuitem[@action='dub-gain']") is not None
    expected = {
        "dub-monitor": ("dub_monitor", "", "Primary-Secondary-End"),
        "dub-show": ("dub_show", "", "Secondary-End"),
        "dub-gain-up": ("dub_adjust_gain", ",1" if dialog else ",true", "Primary-Secondary-equal"),
        "dub-gain-down": ("dub_adjust_gain", ",-1" if dialog else ",false", "Primary-Secondary-minus"),
        FOLLOW: ("smooth_follow_chosen", "", None),
    }
    if dialog:
        expected["dub-gain"] = ("dub_adjust_gain", ",0", "Primary-Secondary-g")
    for action, op, key in (("prev", -1, "Page_Up"), ("next", 1, "Page_Down"), ("range", 2, "Home"), ("repeat", 3, "Insert")):
        expected["dub-" + action] = ("dub_step", f",{op},false", "Secondary-" + key)
        expected["dub-" + action + "-project"] = ("dub_step", f",{op},true", "Primary-Secondary-" + key)

    registrations = defaultdict(list)
    for kind, group, name, tail in re.findall(
            r'\b(reg_sens|toggle_reg_sens|register_action|register_toggle_action)'
            r'\((\w+),(?:X_\()?"([^"]+)"([^;]*);', compact):
        registrations[name].append((kind, group, tail))
    if [(kind, group) for kind, group, _ in registrations["DubMenu"]] != [("register_action", "editor_menu_actions")]:
        errors.append("DubMenu registration")

    paths = defaultdict(list)
    for parent in menus.iter("menu"):
        for item in parent.findall("menuitem"):
            paths[item.get("action")].append(parent.get("action"))
    if len(menus.findall(".//menu[@action='Transport']/menu[@action='DubMenu']")) != 1:
        errors.append("Transport/DubMenu placement")

    by_action, by_chord = defaultdict(list), defaultdict(list)
    for group in keys.findall("Bindings"):
        for item in group.findall("Press/Binding"):
            action, key = item.get("action"), item.get("key")
            if key:
                owner = group.get("name")
                by_action[action].append((owner, chord(key)))
                by_chord[chord(key)].append((owner, action))

    known = set(registrations) | set(paths) | {a.split("/")[-1] for a in by_action}
    for name in sorted(known - expected.keys()):
        if name.startswith("dub-"):
            errors.append(f"{name}: unknown dubbing action")
    for name, (handler, args, key) in expected.items():
        kind = "toggle_reg_sens" if name == FOLLOW else "reg_sens"
        regs = registrations[name]
        if len(regs) != 1 or regs[0][:2] != (kind, "editor_actions"):
            errors.append(f"{name}: expected one {kind} registration")
        else:
            callback = f"sigc::mem_fun(*this,&Editor::{handler})"
            if args:
                callback = f"sigc::bind({callback}{args})"
            if not regs[0][2].endswith("," + callback + ")"):
                errors.append(f"{name}: expected {callback}")
        parents = ["Transport" if name == FOLLOW else "DubMenu"]
        if name.startswith("dub-gain"):
            parents.append("RegionMenuGain")
        if Counter(paths[name]) != Counter(parents):
            errors.append(f"{name}: menu parents {paths[name]} expected {parents}")
        if not key:
            continue
        owner = "Editor" if name.startswith("dub-gain") else "Global"
        action = "Editor/" + name
        if by_action[action] != [(owner, chord(key))]:
            errors.append(f"{name}: expected {key} in {owner}")
        # A focus binding wins over Global. Shared editing bindings are
        # checked before the editor's own bindings in the editor window.
        competitors = [(g, a) for g, a in by_chord[chord(key)]
                       if owner == "Global" or g in {"Editor", "Editing", "MIDI", "Automation", "Global"}]
        if len(competitors) > 1:
            errors.append(f"{name}: collision on {key}: {competitors}")

    arg = "int" if dialog else "bool"
    for file, text, prefix in (("editor.h", header, ""), ("editor_dub_gain.cc", gain, "Editor::")):
        if re.findall(r"\bvoid\s+" + prefix + r"dub_adjust_gain\s*\(\s*(\w+)", text) != [arg]:
            errors.append(f"{file}: expected dub_adjust_gain({arg})")
    if integrated or "cancel_smooth_follow" in header + compact:
        for action in ("follow_playhead_action", "stationary_playhead_action"):
            hook = action + "->signal_toggled().connect(sigc::mem_fun(*this,&Editor::cancel_smooth_follow));"
            if compact.count(hook) != 1:
                errors.append(f"{action}: expected one cancellation callback")
        if not re.search(r"\bload_bindings\s*\(\s*\)\s*;\s*register_actions\s*\(", editor):
            errors.append("load shared bindings before registering editor actions")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--integrated", action="store_true")
    args = parser.parse_args()
    data = load()
    errors = check(**data, integrated=args.integrated)
    if errors:
        sys.exit("\n".join(errors))
    # Negative controls are in memory. A local action can mask a global
    # one even with another spelling of the key and modifier order.
    press = data["keys"].find("./Bindings[@name='Editor']/Press")
    conflict = ET.SubElement(press, "Binding", key="Secondary-Primary-Next", action="Editor/test-shadow")
    if not any("dub-next-project: collision" in e for e in check(**data)):
        sys.exit("missed synthetic shortcut collision")
    press.remove(conflict)
    menu = data["menus"].find(".//menu[@action='DubMenu']")
    duplicate = ET.SubElement(menu, "menuitem", action="dub-gain-down")
    if not any("dub-gain-down: menu parents" in e for e in check(**data)):
        sys.exit("missed synthetic duplicate menu item")
    menu.remove(duplicate)
    data["actions"] = data["actions"].replace('"dub-next"', '"dub-prev"')
    if not any("dub-prev: expected one" in e for e in check(**data)):
        sys.exit("missed synthetic duplicate registration")
    print("PASS  editor actions, generated shortcuts, menu placement, callbacks and negative controls")


if __name__ == "__main__":
    main()
