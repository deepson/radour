# SPDX-License-Identifier: GPL-3.0-or-later
"""Static evidence of potential environment inheritance, without sourcing launchers."""
import ast
import re
import stat

from native import Resolver, member, require


WATCH = ("LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT", "GTK_PATH", "GTK_MODULES", "GTK_IM_MODULE",
         "GTK_EXE_PREFIX", "GDK_PIXBUF_MODULE_FILE", "GDK_PIXBUF_MODULEDIR", "GIO_EXTRA_MODULES",
         "QT_PLUGIN_PATH", "QT_QPA_PLATFORM_PLUGIN_PATH", "QML2_IMPORT_PATH", "SUIL_MODULE_DIR",
         "VAMP_PATH", "LV2_PATH", "ARDOUR_DLL_PATH", "WINEDLLPATH")


def text(root, name):
    file = member(root, name)
    if not file.exists():
        return ""
    info = file.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_size <= 1024 * 1024, "invalid launcher: " + name)
    return file.read_text(encoding="utf-8", errors="replace")


def filter_evidence(source, function):
    """Recognize the two shipped dict-comprehension filters. Unknown code stays unknown."""
    fn = next((f for f in ast.parse(source).body
               if isinstance(f, ast.FunctionDef) and f.name == function), None)
    if not fn:
        return None
    assignments = {s.targets[0].id: s.value for s in fn.body if isinstance(s, ast.Assign)
                   and isinstance(s.targets[0], ast.Name)}
    expr = assignments.get("env")
    if not isinstance(expr, ast.DictComp) or len(expr.generators) != 1:
        return None
    gen = expr.generators[0]
    if (len(gen.ifs) != 1 or ast.unparse(gen.target) != "(k, v)"
            or ast.unparse(expr.key) != "k" or ast.unparse(expr.value) != "v"
            or ast.unparse(gen.iter) != ("environ.items()" if function == "plan" else "parent.items()")):
        return None
    condition = gen.ifs[0]
    if function == "plan" and ast.unparse(condition) == "k in keys or k.startswith('LC_')":
        keys = ast.literal_eval(assignments["keys"])
        return sorted(set(WATCH).intersection(keys))
    if (function == "studio_environment" and isinstance(condition, ast.BoolOp)
            and isinstance(condition.op, ast.And) and len(condition.values) == 2):
        prefix, exact = condition.values
        if (isinstance(prefix, ast.UnaryOp) and isinstance(prefix.op, ast.Not)
                and isinstance(prefix.operand, ast.Call) and ast.unparse(prefix.operand.func) == "k.startswith"
                and isinstance(exact, ast.Compare) and isinstance(exact.ops[0], ast.NotIn)
                and ast.unparse(exact.left) == "k"):
            prefixes = ast.literal_eval(prefix.operand.args[0])
            exclude = ast.literal_eval(exact.comparators[0])
            return sorted(k for k in WATCH if k not in exclude and not k.startswith(prefixes))
    return None


def inheritance(root, resolver, external=None, private=()):
    start = text(root, "start.sh")
    exports = dict(re.findall(r"^export (\w+)=(.*)$", start, re.M))
    bridge = text(root, "runtime/yabridge/yabridge-host.exe")
    installer = text(root, "lib/ardour9/dawlab-installer")
    windows = text(root, "lib/ardour9/dawlab-launch-windows")
    initial = filter_evidence(windows, "studio_environment")
    installer_pass = filter_evidence(installer, "plan")
    changed = sorted(set(exports).intersection(WATCH))
    appended = sorted(k for k in changed if "${" + k in exports[k])
    possible = None if initial is None else sorted(set(initial) | set(changed))
    # These are indications in the script, not proof of what a binary parent passed.
    yabridge = {"exec_wine": bool(re.search(r'^exec "\$WINELOADER"', bridge, re.M)),
                "prepends_winedllpath": 'WINEDLLPATH="$appdir:$WINEDLLPATH"' in bridge,
                "explicit_unset": sorted(set(WATCH).intersection(
                    w for row in re.findall(r"^unset (.+)$", bridge, re.M) for w in row.split()))}
    issues, risks = [], []
    if changed:
        risks.append("Unsanitized external processes may inherit Studio library and toolkit paths")
    if appended:
        risks.append("Direct start retains existing search suffixes, including empty entries")
    if initial is None or installer_pass is None:
        risks.append("Unrecognized or absent Windows launch filter")
    elif initial:
        risks.append("Desktop toolkit overrides can survive the Windows launch filter")
    if yabridge["exec_wine"] and "LD_LIBRARY_PATH" not in yabridge["explicit_unset"]:
        risks.append("The yabridge shell does not explicitly unset LD_LIBRARY_PATH before Wine")
    if yabridge["prepends_winedllpath"]:
        risks.append("The yabridge shell retains the old WINEDLLPATH suffix")
    if exports.get("SUIL_MODULE_DIR") != '"$ARDOUR_DLL_PATH"':
        issues.append("unrecognized Suil module directory")
    if not exports.get("LD_LIBRARY_PATH", "").startswith('"$ARDOUR_DLL_PATH'):
        issues.append("unrecognized library search order")
    if exports.get("ARDOUR_DLL_PATH") != '"$base/lib/ardour9"':
        issues.append("unrecognized Studio library directory")
    if installer_pass:
        issues.append("installer whitelist admits loader overrides")
    result = dict(start_exports=changed, start_preserves_suffix=appended,
                  plain_parent_not_overwritten=sorted(set(WATCH) - set(changed)),
                  windows_filter_passes=initial, possible_after_windows_start=possible,
                  installer_filter_passes=installer_pass, yabridge_shell=yabridge, issues=issues, risks=risks,
                  assumptions="Static assignments and filters only. Binary parent and actual child environment unknown.")
    candidates = sorted(p.name for p in resolver.lib.glob("*.so*") if resolver.host(p.name))
    result["same_name_as_system"] = candidates

    def compare(files, wine=None, lookup=resolver):
        clean = lookup.walk(files, bundled=False, wine=wine)
        inherited = lookup.walk(files, bundled=True, wine=wine)
        overrides = sorted(name for name in set(clean["system"] + clean["internal"])
                           if (resolver.lib / name).exists() or (resolver.lib / name).is_symlink())
        return dict(studio_overrides=overrides, clean_issues=clean["issues"],
                    inherited_issues=inherited["issues"], path_tags=clean["path_tags"])

    wine = member(root, "runtime/wine/lib/wine/x86_64-unix")
    files = [member(root, f) for f in ("runtime/wine/bin/wine", "runtime/yabridge/yabridge-host.exe.so",
                                      "runtime/wine/lib/wine/x86_64-unix/winex11.so",
                                      "runtime/wine/lib/wine/x86_64-unix/opengl32.so")]
    if all(p.is_file() for p in files):
        result["wine_model"] = compare(files, wine)
    else:
        result["wine_model"] = None
    if external is not None:
        require(stat.S_ISREG(external.lstat().st_mode), "expected regular external host ELF")
        # A foreign host may have its own launcher and a private library directory.
        lookup = Resolver(root, [*private, *resolver.system])
        model = compare([external.resolve(strict=True)], lookup=lookup)
        model["also_in_private_dirs"] = [s for s in model["studio_overrides"]
                                         if any((folder / s).is_file() for folder in private)]
        result["external_model"] = model
    return result
