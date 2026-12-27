# SPDX-License-Identifier: GPL-3.0-or-later
"""Two intentionally broken VST entry points. Only for a throwaway test prefix."""
import json
import os
from pathlib import Path
import shutil
import subprocess as sp


def build(folder):
    for name, action in [("Exit", "ExitProcess(17);"), ("Slow", "Sleep(52000);")]:
        source = folder/(name+".c")
        source.write_text('#include <windows.h>\n'
                          '__declspec(dllexport) void* VSTPluginMain(void* callback) {\n'
                          '    (void)callback; ' + action + ' return NULL;\n}\n')
        sp.run(["x86_64-w64-mingw32-gcc", "-std=c11", "-O2", "-nostdlib", "-shared",
                "-Wl,--entry,0,--no-insert-timestamp,--exclude-all-symbols", "-o",
                name+".dll", source, "-lkernel32"], cwd=folder, check=True)


def exercise(prefix, directory, helper):
    if (Path(__file__) != Path("/winhost/test_quarantine.py") or Path.cwd() != Path("/test")
            or os.environ["HOME"] != "/test/home" or Path("/dev/snd").exists()):
        raise RuntimeError("private fixture only")

    def call(*args):
        return json.loads(sp.check_output([helper, *args], timeout=115))

    plugins = prefix/"drive_c/VstPlugins"
    crash, hang = plugins/"Exit.dll", plugins/"Slow.dll"
    for target in (crash, hang):
        shutil.copyfile(Path("/test")/target.name, target)
    found = call()
    assert found["candidates"] == 4 and not found["activated"] and not found["quarantined"]
    assert not (directory/"scan").exists()
    crash.touch()
    mismatch = sp.run([helper, "--sync", "--review", found["review"]], capture_output=True, timeout=10)
    assert mismatch.returncode and "Повторите поиск" in json.loads(mismatch.stdout)["error"]
    assert not list(directory.glob("gpui-*.json")) and not list(directory.glob("scan/*/scan-results.json"))
    result = call("--sync", "--details", "--review", call()["review"])
    assert result["count"] == 2 and result["quarantined"] == 2 and result["skipped"] == 2, result
    report, = directory.glob("scan/*/scan-results.json")
    files = json.loads(report.read_bytes())["files"]
    assert "нет ответа" in files[str(hang)]["reason"], files
    assert files[str(crash)]["quarantined"] and files[str(crash)]["reason"]
    assert len(result["files"]) == 4 and [f["failed"] for f in result["files"]] == [True, True, False, False]
    assert all("Карантин" in f["title"] for f in result["files"][:2])
    print("PASS scanner exit and timeout", result["errors"], flush=True)
    selection, = directory.glob("gpui-*.json")
    keys = json.loads(selection.read_bytes())["keys"]
    assert call()["quarantined"] == 2
    second = call("--sync")
    assert second["count"] == 2 and all("карантин" in e for e in second["errors"]), second
    # Replace the timed-out DLL with a known good one. Remove the source so
    # its stable class ID now belongs only to the updated path.
    (plugins/"ClickProbe.dll").replace(hang)
    updated = call("--sync")
    assert updated["count"] == 2 and updated["quarantined"] == 1, updated
    files = json.loads(report.read_bytes())["files"]
    assert files[str(hang)]["classes"][0]["name"]
    retried = call("--sync", "--retry-failed")
    assert retried["quarantined"] == 1 and "карантин" not in retried["errors"][0], retried
    assert json.loads(selection.read_bytes())["keys"] == keys
    print("PASS unchanged failures skipped, modified DLL recovered, explicit retry, stable IDs", flush=True)
