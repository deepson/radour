#!/usr/bin/env -S python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Static Linux x86-64 LV2 editor dependency and child-process path audit."""
import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re
import sys
import stat

from elftools.common.exceptions import ELFError

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from native import DEFAULT_DIRS, Resolver, member, require
from inheritance import inheritance


UI = "http://lv2plug.in/ns/extensions/ui#"
X11 = "libsuil_x11_in_gtk2.so"
MODULES = {"libsuil.so.0": "suil_instance_new", "libytk.so.2": "gtk_socket_new",
           "libydk.so.2": "gdk_x11_display_get_xdisplay", X11: "suil_wrapper_new"}


def inventory(root, saved):
    if saved:
        return json.loads(saved.read_bytes())
    # Only import the trusted companion in the tools checkout, never one from Studio.
    require((HERE.parent / "plugin_ui.py").is_file(), "supply --inventory from plugin_ui.py --json")
    sys.path.insert(0, str(HERE.parent))
    import plugin_ui
    return plugin_ui.inventory(root)


def routes(index, data):
    """Reuse the existing Turtle inventory and reconcile it with the selected kit."""
    require(index["schema"] == data["schema"] == 1, "unknown inventory schema")
    bundles = index["bundles"]
    expected = {(name, uri) for name, info in bundles.items() for uri in info["plugins"]}
    require(len(expected) == index["plugins"] == len(data["plugins"]) > 0, "inventory count mismatch")
    counts, editors, dsps, types, issues = defaultdict(Counter), set(), set(), Counter(), set()
    for name, summary in data.get("bundles", {}).items():
        if summary.get("unlisted"):
            issues.add(f"{name}: unlisted metadata")
    for plugin in data["plugins"]:
        key = bundle, uri = plugin["bundle"], plugin["uri"]
        require(key in expected, "different package or duplicate inventory URI")
        expected.remove(key)
        info = bundles[bundle]
        declared = set(info["interfaces"].get(uri, []))
        actual = {name for editor in plugin["editors"] for name in editor["binaries"]}
        require(declared == actual and not plugin.get("inventory_conflict"), "inconsistent UI inventory")
        counts[bundle][plugin["status"]] += 1
        if not declared and plugin["status"] in ("removed_missing_binary", "not_declared"):
            continue
        if plugin["status"] != "candidate" or not plugin["editors"]:
            issues.add(f"{bundle}: {plugin['reason']}")
        for editor in plugin["editors"]:
            for kind in editor["types"]:
                types[kind.removeprefix(UI)] += 1
            if editor["types"] != [UI + "X11UI"]:
                issues.add(f"{bundle}: no verified YTK route for {','.join(editor['types'])}")
                continue
            if editor["status"] != "candidate" or len(editor["binaries"]) != 1:
                issues.add(f"{bundle}: unresolved X11 editor")
                continue
            require(len(plugin["dsp"]) == 1, "ambiguous DSP")
            dsp, ui = plugin["dsp"][0], editor["binaries"][0]
            require(dsp in info["binaries"] and ui in info["binaries"], "binary outside inventory")
            editors.add(f"LV2/{bundle}/{ui}")
            dsps.add(f"LV2/{bundle}/{dsp}")
    return dict(counts={k: dict(v) for k, v in counts.items()}, types=dict(types),
                editors=sorted(editors), dsp=sorted(dsps), issues=sorted(issues))


def audit(root, data, system=DEFAULT_DIRS, external=None, private=()):
    root = root.resolve(strict=True)
    manifest = member(root, "share/dawlab/lv2.json")
    metadata = manifest.lstat()
    require(stat.S_ISREG(metadata.st_mode) and metadata.st_size <= 16 * 1024**2, "invalid LV2 inventory")
    index = json.loads(manifest.read_bytes())
    selected = routes(index, data)
    resolver = Resolver(root, system)
    issues = set(selected["issues"])
    app = [p for p in resolver.lib.iterdir() if re.fullmatch(r"ardour-\d+(?:\.\d+)+", p.name)]
    require(len(app) == 1, "expected one versioned Studio executable")
    graph = {"studio": resolver.walk(app)}
    checks = {}
    groups = {"host": MODULES, "ui": {k: "lv2ui_descriptor" for k in selected["editors"]},
              "dsp": {k: "lv2_descriptor" for k in selected["dsp"]}}
    for group, files in groups.items():
        roots = []
        for name, symbol in files.items():
            path = member(resolver.lib, name, links=group == "host")
            if not path.is_file():
                issues.add("missing component: " + name)
                continue
            node = resolver.inspect(path, symbols=True)
            checks[name] = dict(symbol=symbol, exported=symbol in node.symbols)
            if symbol not in node.symbols:
                issues.add(f"{name}: missing export {symbol}")
            if group == "host" and name != X11 and node.soname != name:
                issues.add("wrong bundled SONAME: " + name)
            roots.append(path)
        graph[group] = resolver.walk(roots)
    for group, info in graph.items():
        issues.update(f"{group}: {item}" for item in info["issues"])
    if not selected["editors"]:
        issues.add("no verifiable X11 UI in indexed bundles")

    def union(field):
        return set().union(*(graph[g][field] for g in ("ui", "dsp", "host")))

    libraries = union("system")
    toolkit = sorted(s for s in libraries | union("internal")
                     if re.match(r"lib(?:gtk[-+]|gdk[-+]|Qt[456])", s))
    if toolkit:
        issues.add("unexpected GTK/GDK or Qt in X11 chain: review toolkit and ABI isolation")
    child = inheritance(root, resolver, external, private)
    issues.update(child["issues"])
    for model in ("wine_model", "external_model"):
        if child.get(model) and child[model]["studio_overrides"]:
            issues.add("potential Studio override in " + model)
    return dict(schema=1, inventory=selected, exports=checks, graph=graph, toolkit=toolkit,
                direct_system=sorted(union("direct")), all_system=sorted(libraries),
                extra_over_studio=sorted(libraries - set(graph["studio"]["system"])),
                inheritance=child, issues=sorted(issues),
                limitations=["X11 or Xwayland, working GL driver and fonts must be checked separately.",
                             "No dlopen, display, sessions, EXE or plugin code. No guarantee of UI functionality.",
                             "Static search model ignores cache, hwcaps and RPATH/RUNPATH (path_tags).",
                             "Environment observations are conditional, not traces of subprocesses."])


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--studio", type=Path, required=True)
    parser.add_argument("--inventory", type=Path, help="saved plugin_ui.py --json report for this package")
    parser.add_argument("--lib-dir", type=Path, action="append", help="replace system search directories (repeatable)")
    parser.add_argument("--external-host", type=Path, help="optional native ELF for a static inheritance comparison")
    parser.add_argument("--external-lib-dir", type=Path, action="append", default=[],
                        help="additional private directory, for --external-host only (repeatable)")
    args = parser.parse_args()
    if args.external_lib_dir and not args.external_host:
        parser.error("--external-lib-dir requires --external-host")
    if any(not p.is_dir() for p in (args.lib_dir or []) + args.external_lib_dir):
        parser.error("library search path is not a directory")
    try:
        index = inventory(args.studio, args.inventory)
        result = audit(args.studio, index, args.lib_dir or DEFAULT_DIRS, args.external_host, args.external_lib_dir)
    except (OSError, ValueError, ELFError, TypeError, KeyError, IndexError, AttributeError, RuntimeError, StopIteration, SyntaxError) as error:
        parser.exit(2, f"Cannot complete LV2 UI audit: {error}\n")
    print(json.dumps(result, indent=2, ensure_ascii=False, sort_keys=True))
    return int(bool(result["issues"]))


if __name__ == "__main__":
    sys.exit(main())
