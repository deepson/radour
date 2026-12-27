# SPDX-License-Identifier: GPL-3.0-or-later
"""Build two private, fault-injecting variants. Never alter the original probes."""
from pathlib import Path
import subprocess as sp

UI = Path(__file__).resolve().parents[1]/"ui_win_probe"
LIBS = UI.parents[2]/"libs"

# Values outside the normal input signal. The caller opens the gate only
# after verifying dry bypass on both the late block and the following one.
FAULTS = r"""
    if (MARKER == 1.25f) {
        for (int attempt=0; attempt<500; ++attempt) {
            if (GetFileAttributesW(L"C:\\resume-FORMAT") != INVALID_FILE_ATTRIBUTES) break;
            Sleep(1);
        }
    }
    if (MARKER == 1.5f) ExitProcess(97);
"""


def fault_modules(probe):
    for v3 in (False, True):
        base = UI/"vst3" if v3 else UI
        name = "probe.cpp" if v3 else "probe.c"
        out = probe/("v3" if v3 else "v2")
        dll = "ClickProbe3.vst3" if v3 else "ClickProbe.dll"
        source = (base/name).read_text()
        anchor = ("int32 cursor = 0;" if v3 else
                  "static void replace(AEffect *effect, float **input, float **output, int frames) {")
        if source.count(anchor) != 1:
            raise ValueError("synthetic process() changed")
        marker = ("(n ? data.inputs->channelBuffers32[0][0] : 0.f)" if v3 else
                  "(frames ? input[0][0] : 0.f)")
        code = FAULTS.replace("MARKER", marker).replace("FORMAT", "vst3" if v3 else "vst2")
        (out/name).write_text(source.replace(anchor, anchor+code))
        compiler = (["x86_64-w64-mingw32-g++", "-std=c++17", "-fno-exceptions", "-fno-rtti",
                     "-fno-threadsafe-statics", "-isystem", LIBS/"vst3"] if v3 else
                    ["x86_64-w64-mingw32-gcc", "-std=c11", "-ffreestanding", "-I", LIBS/"ardour"])
        sp.run([*compiler, "-O2", "-fno-fast-math", "-I", base, "-DUNICODE", "-fno-stack-protector",
                "-nostdlib", "-shared", "-s", "-Wl,--entry,0,--no-insert-timestamp,--exclude-all-symbols",
                "-o", dll, name, "-luser32", "-lgdi32", "-lkernel32", "-lmsvcrt-os"], check=True, cwd=out)
