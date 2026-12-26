# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the editor controller, live MCP dispatcher and Lua on Dummy, without GTK or HTTP."""
import argparse
import ast
import os
from pathlib import Path
import re
import subprocess as sp
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def git(*args):
    return sp.check_output(["git", *args], cwd=ROOT, encoding="utf-8")


def fragment(text, start, end):
    # Fail on source drift rather than running a hand-maintained imitation.
    a = text.index(start)
    return text[a:text.index(end, a + len(start))]


def controller(ref):
    src = git("show", ref + ":gtk2_ardour/editor_dubbing.cc")
    dialog = git("show", ref + ":gtk2_ardour/dub_dialog.cc")
    step = fragment(src, "\tvoid step (int op", "\t\tconst auto dest =")
    selection = fragment(step, "\t\t\teditor.begin_reversible_selection_op", "\t\t} else {")
    step = step.replace(selection, '\t\t\tthrow std::logic_error ("range selection outside test");\n')
    if "request_locate (" not in step:
        raise ValueError("editor locate moved outside extracted path")
    return "\n".join([
        fragment(src, "constexpr size_t max_document", "bool\nread_document"),
        fragment(src, "DubSettings\ndecode_settings", "} // namespace"),
        """struct Controller {
            Session& owner;
            AudioTimeAxisView view;
            Session& session () const { return owner; }
            AudioTimeAxisView* active () { return &view; }
            void show (bool) { throw std::logic_error ("empty editor scope"); }
            struct Message { void message (const std::string&) {} } *dialog = nullptr;
            void changed () { filtered.clear (); cursors.clear (); }
            std::string notice, revision, document_id, raw;
            Rows rows;
            DubSettings defaults;
            std::map<std::string, DubSettings> overrides;
            std::map<std::string, Dubbing::Cursor> cursors;""",
        fragment(src, "\tstd::map<std::string, Indices> roles;", "#ifdef"),
        fragment(src, "\tstd::string stamp (", "\tARDOUR::Session& session"),
        fragment(src, "\tDubSettings settings (", "\tstatic std::unique_ptr<XMLNode> encode"),
        fragment(src, "\tbool decode (", "\tvoid changed ("),
        fragment(src, "\tvoid load ()", "\tvoid draw_track ("),
        step, "(void) number; (void) count; (void) requested; }\n};",
        "size_t highlight (Session* _session, Dubbing::CueBook& _book, const DubSettings& _saved) {",
        fragment(dialog, "const auto ms = static_cast<int64_t> (_session->transport_sample", "const bool hold ="),
        "return id; }",
    ])


def build_and_run(args, tmp):
    base = args.build_root.resolve()
    build = base / "build"
    ui, lua = [git("rev-parse", "--verify", "--end-of-options", name + "^{commit}").strip()
               for name in (args.ui_ref, args.lua_ref)]
    print("UI/MCP", ui, "Lua", lua, flush=True)
    for path in ["gtk2_ardour/dub_navigation.h", "gtk2_ardour/dub_cues.h"]:
        if git("diff", "--name-only", ui, lua, "--", path):
            raise ValueError("incompatible cue headers: " + path)
    for ref, names in [
        (ui, ["gtk2_ardour/" + p for p in ("dub_draft.h", "dub_cuebook.h", "dub_navigation.h", "dub_cues.h")]),
        (ui, ["libs/surfaces/mcp_http/" + p for p in ("mcp_cues.cc", "mcp_cues.h", "mcp_owner.h")]),
        (lua, ["libs/ardour/dawlab_lua_cues." + ext for ext in ("cc", "h")]),
    ]:
        for name in names:
            dest = tmp / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(git("show", ref + ":" + name), encoding="utf-8")
    (tmp / "editor.inc").write_text(controller(ui), encoding="utf-8")

    cache = {}
    for line in (build / "c4che/_cache.py").read_text().splitlines():
        key, _, val = line.partition(" = ")
        if key in {"CXX", "CXXFLAGS", "DEFINES"} or key.startswith("INCLUDES_"):
            cache[key] = ast.literal_eval(val)
    includes = [tmp, tmp / "gtk2_ardour", base / "libs/ardour/test", base / "libs", build / "libs"]
    for prefix in [base / "libs", build / "libs"]:
        for folder in [prefix, prefix / "ctrl-interface"]:
            includes.extend(p for p in folder.iterdir() if p.is_dir())
    for key, paths in cache.items():
        if key.startswith("INCLUDES_"):
            includes.extend(p for p in paths if p)
    flags = cache["CXXFLAGS"] + ["-O0", "-Wno-deprecated-declarations", "-pthread"]
    flags += ["-D" + d for d in cache["DEFINES"]] + ["-I" + str(p) for p in dict.fromkeys(includes)]
    sources = [Path(__file__).resolve().with_suffix(".cc"), tmp / "libs/surfaces/mcp_http/mcp_cues.cc",
               tmp / "libs/ardour/dawlab_lua_cues.cc", base / "libs/ardour/test/test_ui.cc"]
    if any(d.startswith("LXVST_SUPPORT") for d in cache["DEFINES"]):
        sources.append(base / "libs/ardour/test/dummy_lxvst.cc")
    libs = [base / "rust-daw/target/release/libdaw_cues.a", "-ldl", "-lm"]
    for lib in ["ardour", "evoral", "temporal", "pbd"]:
        libs.extend(["-L" + str(build / "libs" / lib), "-l" + lib])
    libs.append(build / "libs/lua/libliblua.a")
    libs += sp.check_output(["pkg-config", "--libs", "giomm-2.4", "libxml-2.0"], text=True).split()
    env = dict(PATH=os.environ["PATH"], HOME=str(tmp), TMPDIR=str(tmp), LC_ALL="C", LD_LIBRARY_PATH=str(tmp),
               XDG_CONFIG_HOME=str(tmp), XDG_CACHE_HOME=str(tmp), XDG_DATA_HOME=str(tmp),
               XDG_RUNTIME_DIR=str(tmp), XDG_STATE_HOME=str(tmp), ARDOUR_NO_PATCHFILES="1",
               ARDOUR_DLL_PATH=str(build / "libs"), ARDOUR_CONFIG_PATH=f"{base}:{build}:{build}/gtk2_ardour",
               ARDOUR_DATA_PATH=f"{base}/share:{build}:{build}/gtk2_ardour",
               ARDOUR_BACKEND_PATH=str(build / "libs/backends/dummy"),
               ARDOUR_PANNER_PATH=str(build / "libs/panners"))
    for lib in (build / "libs").rglob("lib*.so"):
        info = sp.check_output(["readelf", "-d", lib], text=True, env=dict(os.environ, LC_ALL="C"))
        soname = re.search(r"SONAME.*?\[([^\]]+)\]", info)
        target = tmp / (soname[1] if soname else lib.name)
        if not target.exists():
            target.symlink_to(lib.resolve())
    test = tmp / "parity"
    sp.run(cache["CXX"] + flags + sources + libs + ["-o", test], cwd=tmp, env=env, check=True)
    differences = False
    for i in range(args.repeat):
        profile = tmp / ("run-" + str(i))
        profile.mkdir()
        isolated = {k: str(profile) if k.startswith("XDG_") or k in ("HOME", "TMPDIR") else v
                    for k, v in env.items()}
        result = sp.run([test, profile], cwd=profile, env=isolated, timeout=60)
        if result.returncode == 2:
            differences = True
        else:
            result.check_returncode()
    if differences and args.strict:
        raise SystemExit(2)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--build-root", type=Path, default=ROOT, help="matching configured and built Ardour checkout")
    parser.add_argument("--ui-ref", default="daw-lab")
    parser.add_argument("--lua-ref", default="lab/lua")
    parser.add_argument("--strict", action="store_true", help="exit 2 even for known differences")
    parser.add_argument("--repeat", type=int, default=1)
    options = parser.parse_args()
    if options.repeat < 1:
        parser.error("--repeat must be positive")
    with tempfile.TemporaryDirectory(prefix="cues-parity-") as work:
        build_and_run(options, Path(work))
