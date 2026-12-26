#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Check the actual Suil sources on private copies without Waf or a display."""
import ast
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest


HERE = Path(__file__).resolve().parent
SUIL = Path("libs/tk/suil")
MODULE = "libsuil_x11_in_gtk2.so"
FLAG = "DAWLAB_SUIL_ORIGIN"


class Targets:
    """Capture definitions passed to each target by the isolated build function."""
    def __init__(self, program, target, libdir):
        self.env = dict(DEST_OS=target, PROGRAM_NAME=program, LIBDIR=str(libdir),
                        build_target="x86_64", compiler_flags_dict=dict(pic="-fPIC", c99="-std=c99"))

    def is_defined(self, key):
        return key == "HAVE_LV2_1_16_0"

    def shlib(self, **kw):
        self.loader = SimpleNamespace(**kw)
        return self.loader

    def __call__(self, **kw):
        self.wrapper = SimpleNamespace(**kw)


def target_function(path):
    # No Waf import, no configure, no execution of the top level of wscript.
    [fn] = [n for n in ast.parse(path.read_text()).body
            if isinstance(n, ast.FunctionDef) and n.name == "build"]
    namespace = dict(sys=sys, SUIL_VERSION="0.10.8")
    exec(compile(ast.Module(body=[fn], type_ignores=[]), "suil/wscript", "exec"), namespace)
    return namespace["build"]


class RelocationTest(unittest.TestCase):
    def test_selective_relocation(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        root = Path(work.name).resolve()
        src = root / SUIL
        shutil.copytree(HERE.parents[2] / SUIL, src, symlinks=True)
        env = dict(PATH="/usr/bin:/bin", HOME=str(root), TMPDIR=str(root), LC_ALL="C.UTF-8",
                   GIT_CONFIG_NOSYSTEM="1", GIT_CEILING_DIRECTORIES=str(root.parent))

        def run(*args, **kw):
            return subprocess.run(args, cwd=root, env=env, check=True, **kw)

        build = target_function(src / "wscript")
        staged = root / "до переноса"
        staged.mkdir()
        studio = root / "Студия 02/lib/ardour9"
        external = root / "Плагин 03/модули"
        for folder in (studio, external):
            folder.parent.mkdir(parents=True)
        # The independent build has a configured location distinct from the host.
        for program, target, expected in (("Ardour", "linux", False), ("DAWLab", "freebsd", False),
                                          ("DAWLab", "linux", True)):
            targets = Targets(program, target, external)
            build(targets)
            self.assertEqual(FLAG in targets.loader.defines, expected)
            self.assertNotIn(FLAG, targets.wrapper.defines)
            self.assertEqual(targets.loader.install_path, str(external))
            self.assertEqual(targets.wrapper.install_path, str(external))
            if program == "Ardour":
                upstream = targets.loader

        # Simulate the missing target macros only in preprocessing; no libc substitution.
        for macro in ("__GLIBC__", "__linux__"):
            text = f'#include <features.h>\n#undef {macro}\n#include "suil_internal.h"\n'
            pp = run("cc", "-E", "-P", "-I", src, *["-D" + d for d in targets.loader.defines],
                     "-x", "c", "-", input=text.encode(), stdout=subprocess.PIPE).stdout
            self.assertNotIn(b"$ORIGIN", pp)
            self.assertIn(bytes(external), pp)

        def shared(output, obj, sources, *flags):
            run("cc", "-O2", *obj.cflags, "-shared", "-I", src, *["-D" + d for d in obj.defines],
                *flags, *sources, "-ldl", "-o", output)

        # The real loader is built twice, using only the captured flags and C files.
        for name, obj in (("upstream", upstream), ("studio", targets.loader)):
            library = staged / (name + ".so")
            shared(library, obj, [src / f for f in obj.source.split()])
            data = library.read_bytes()
            self.assertEqual(b"$ORIGIN\0" in data, name == "studio")
            self.assertEqual(bytes(external) in data, name == "upstream")

        for number in (17, 29):
            shared(staged / f"{number}.so", targets.wrapper, [HERE / "probe.c"], f"-DMODULE_ID={number}")
        shared(staged / "ui.so", targets.wrapper, [HERE / "probe.c"], "-DINDEPENDENT_UI")
        external.mkdir()
        (staged / "29.so").rename(external / MODULE)
        (staged / "ui.so").rename(external.parent / "ui.so")
        (staged / "17.so").rename(staged / MODULE)
        staged.rename(studio)
        for name in ("upstream", "studio"):
            run("cc", "-std=c99", "-I", src, HERE / "probe.c", studio / (name + ".so"), "-o", root / name)

        def check(name, override, expected, dll=external):
            # A different DLL path must not silently affect Suil's selection.
            config = dict(env, ARDOUR_DLL_PATH=str(dll))
            if override is not None:
                config["SUIL_MODULE_DIR"] = str(override)
            proc = subprocess.run([root / name, external.parent / "ui.so", dll,
                                   config.get("SUIL_MODULE_DIR", "<unset>")], env=config, cwd=root,
                                  capture_output=True, text=True)
            self.assertEqual(proc.returncode, 3 if expected is None else 0, proc.stderr)
            if expected is None:
                self.assertIn("Failed to open module", proc.stderr)
                self.assertIn(f"{override or '$ORIGIN'}/{MODULE}", proc.stderr)
            else:
                self.assertEqual(proc.stdout.strip(), str(expected))

        check("upstream", None, 29)
        check("upstream", studio, 17)
        check("studio", None, 17)
        check("studio", "", 17)
        check("studio", studio, 17, dll=studio)
        check("studio", external, 29, dll=studio)
        check("studio", root / "отсутствует", None)
        (studio / MODULE).rename(root / "отложенный модуль")
        check("studio", None, None)
        check("studio", "", None)
        check("studio", external, 29, dll=studio)


if __name__ == "__main__":
    unittest.main()
