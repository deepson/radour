# SPDX-License-Identifier: GPL-3.0-or-later
"""Profile the stock and quark Region serializers on the very same objects."""
import argparse
import csv
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "experiments"))
sys.dont_write_bytecode = True
import pending_experiment as lab

FIELDS = ("trial", "by_id", "regions", "curves", "properties_ns", "basic_ns",
          "envelope_ns", "forward_ns", "inverse_ns", "events_ns", "total_ns")
EXCLUDED = (("Envelope", "envelope"), ("FadeIn", "fade_in"), ("FadeOut", "fade_out"),
            ("InverseFadeIn", "inverse_fade_in"), ("InverseFadeOut", "inverse_fade_out"))


def method(file, start, end):
    text = (lab.REPO / "libs/ardour" / file).read_text()
    first = text.index("\nXMLNode&\n" + start)
    return text[first:text.index("\n" + end, first)]


def instrument(use_cache=False):
    replace = lab.replace_once
    region = method("region.cc", "Region::state () const", "XMLNode&\nRegion::get_state ()")
    begin = region.index("for (OwnedPropertyList::iterator")
    end = region.index('node->set_property ("id", id ());')
    loop = region[begin:end]
    old = "".join(f'\t\tif (!strcmp(i->second->property_name(), (const char*)"{n}")) continue;\n'
                  for n, _ in EXCLUDED)
    # Both versions come from the same loop. Reject unreviewed changes to the filter.
    ids = """		const PBD::PropertyID key = i->first;
		if (key == Properties::envelope.property_id
		    || key == Properties::fade_in.property_id
		    || key == Properties::fade_out.property_id
		    || key == Properties::inverse_fade_in.property_id
		    || key == Properties::inverse_fade_out.property_id) {
			continue;
		}
"""
    raw = loop if old in loop else replace(loop, ids, old)
    candidate = replace(raw, old, ids)
    region = replace(region, loop, """
    ++sums.regions;
    if (validate_keys) {
        for (const auto& entry : *_properties) {
            if (entry.first != entry.second->property_id ()) throw runtime_error ("Bad property key");
        }
    }
    const auto t0 = Tick::now ();
    if (by_id) {
""" + candidate + "} else {" + raw + "} sums.properties += elapsed (t0);\n")
    auto = method("automation_list.cc", "AutomationList::get_state ()", "int\nAutomationList::deserialize_events")
    # Use the original text generator for every reference. In the candidate
    # path the scoped cache is shared across clips just as in Playlist::state.
    auto = replace(auto, "FadeEventCache::current ()",
                   "(by_id ? FadeEventCache::current () : nullptr)" if use_cache else "static_cast<FadeEventCache*> (nullptr)")
    auto = replace(auto, "return state (true, true);", "return AutomationList::state (true, true);")
    auto = replace(auto, "root->add_child_nocopy (serialize_events (need_lock));", """
        const auto started = Tick::now ();
        root->add_child_nocopy (AutomationList::serialize_events (need_lock));
        sums.events += elapsed (started);
        ++sums.curves;""")
    audio = method("audioregion.cc", "AudioRegion::get_basic_state ()", "int\nAudioRegion::_set_state")
    audio = replace(audio, "XMLNode& node (get_basic_state());",
                    "auto stamp = Tick::now (); XMLNode& node (AudioRegion::get_basic_state());")
    for marker, phase in (
        ('child = node.add_child ("Envelope");', 'basic'),
        ('child = node.add_child (X_("FadeIn"));', 'envelope'),
        ('if (_inverse_fade_in) {', 'forward'),
        ('child = node.add_child (X_("FadeOut"));', 'inverse'),
        ('if (_inverse_fade_out) {', 'forward'),
    ):
        audio = replace(audio, marker, f'sums.{phase} += elapsed (stamp); stamp = Tick::now ();\n' + marker)
    end = audio.rindex("return node;")
    audio = audio[:end] + "sums.inverse += elapsed (stamp);\n" + audio[end:]
    for _, name in EXCLUDED:
        audio = replace(audio, f"(_{name}->get_state ()", f"(_{name}->AutomationList::get_state ()")
    return replace((HERE / "region_probe.cc").read_text(), "// METHODS", region + auto + audio)


def report(rows):
    if len(rows) < 6 or (len(rows) - 2) % 4:
        raise ValueError("Incomplete paired series")
    for trial, row in enumerate(rows, -2):
        expected = trial == -1 if trial < 0 else (trial % 4 in (1, 2)) != bool((trial // 4) % 2)
        if (row["trial"] != trial or row["by_id"] != expected or row["regions"] != rows[0]["regions"]
                or row["curves"] != rows[0]["curves"] or min(row[k] for k in FIELDS[2:]) <= 0):
            raise ValueError(f"Bad trial {row}")
        fades = row["envelope_ns"] + row["forward_ns"] + row["inverse_ns"]
        if (row["events_ns"] > fades or row["properties_ns"] > row["basic_ns"]
                or row["basic_ns"] + fades > row["total_ns"]):
            raise ValueError(f"Bad timing {row}")
    for mode in (0, 1):
        cases = [r for r in rows[2:] if r["by_id"] == mode]
        print("quarks" if mode else "names", len(cases), "runs, median in ms")
        for key in FIELDS[4:]:
            print(key, f"{statistics.median(r[key] for r in cases) / 1e6:.3f}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--regions", type=int, default=10000)
    parser.add_argument("--cycles", type=int, default=4, help="Four paired trials per cycle")
    parser.add_argument("--cache", action="store_true", help="also enable fade reuse on the quark path")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--csv", type=Path)
    mode.add_argument("--report", type=Path)
    args = parser.parse_args()
    if args.report:
        with args.report.open(newline="") as fp:
            report([{k: int(v) for k, v in row.items()} for row in csv.DictReader(fp)])
        return
    if not 1 <= args.regions <= 10000 or not 1 <= args.cycles <= 20 or args.csv.exists():
        parser.error("Use 1–10000 regions, 1–20 cycles and a new CSV")
    with tempfile.TemporaryDirectory(prefix="region-phases-") as tmp:
        work = Path(tmp)
        prefix = lab.build(work, probe_source=instrument(args.cache))
        pcm = lab.stop.test_pcm
        seed = pcm.seed_session(work, prefix / "bin", pcm.reference_audio()["24"])
        job = work / "run"
        job.mkdir()
        session = job / "Base"
        lab.stop.make_fixture(seed, session, args.regions)
        cmd = [work / "native", session, str(args.regions), str(args.cycles)]
        try:
            proc = subprocess.run(cmd, cwd=job, env=lab.isolated_env(job, prefix),
                                  text=True, capture_output=True, timeout=45 + args.cycles * 5)
        except subprocess.TimeoutExpired as err:
            print(err.stdout.decode(errors="replace") if err.stdout else "No probe output", flush=True)
            if err.stderr:
                print(err.stderr.decode(errors="replace"), file=sys.stderr, flush=True)
            raise
        lines = proc.stdout.splitlines()
        ok = [s for s in lines if s.startswith(f"IDENTICAL {args.regions} ")]
        if proc.returncode or len(ok) != 1 or "[ERROR]" in proc.stdout:
            raise RuntimeError(f"Probe failed {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        print(ok[0])
        rows = [dict(zip(FIELDS, map(int, s.split()[1:]), strict=True)) for s in lines if s.startswith("TRIAL ")]
        if len(rows) != args.cycles * 4 + 2 or rows[0]["regions"] != args.regions:
            raise ValueError("Missing or unexpected captures")
        report(rows)
        with args.csv.open("x", newline="") as fp:
            writer = csv.DictWriter(fp, fieldnames=FIELDS, lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)


if __name__ == "__main__":
    main()
