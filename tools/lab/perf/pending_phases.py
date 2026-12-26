# SPDX-License-Identifier: GPL-3.0-or-later
"""Split a real Dummy capture's pending save into timed phases (Linux)."""
import argparse
import csv
from functools import partial
import math
from pathlib import Path
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "experiments"))
sys.dont_write_bytecode = True
import pending_experiment as experiment

original_source = experiment.isolated_source
extra = ("build_us", "rename_us", "destroy_us")
experiment.COLUMNS += extra
base_columns = experiment.COLUMNS
parts = ("sources_us", "regions_us", "routes_us", "playlists_us")


def timed_source():
    # Keep the existing XMLTree lifetime and lock order. C++ destroys automatic
    # variables in reverse declaration order, even after the return statement.
    replace = experiment.replace_once
    text = original_source()
    text = replace(text, "static int pending_calls = 0;", """
static int pending_calls = 0;
static gint64 build_us, rename_us, before_destroy, after_destroy;
struct Stamp {
    gint64& time;
    ~Stamp () { time = g_get_monotonic_time (); }
};
""")
    text = replace(text, "XMLTree tree;", """
    Stamp after {after_destroy};
    XMLTree tree;
    Stamp before {before_destroy};""")
    text = replace(text, "tree.set_root (&state (false, fork_state, for_archive, only_used_assets));", """
        const auto start_state = g_get_monotonic_time ();
        tree.set_root (&state (false, fork_state, for_archive, only_used_assets));
        build_us = g_get_monotonic_time () - start_state;""")
    text = replace(text, "if (::g_rename (tmp_path.c_str(), xml_path.c_str()) != 0) {", """
        const auto start_rename = g_get_monotonic_time ();
        const int rename_result = ::g_rename (tmp_path.c_str(), xml_path.c_str());
        rename_us = g_get_monotonic_time () - start_rename;
        if (rename_result != 0) {""")
    return replace(text, "<< pending_calls << std::endl;", """
        << pending_calls << ' ' << build_us << ' ' << rename_us << ' '
        << (after_destroy - before_destroy) << std::endl;""")


def state_source():
    """Include the real Session::state in the probe only, without modifying libardour."""
    replace = experiment.replace_once
    src = (experiment.REPO / "libs/ardour/session_state.cc").read_text()
    start = src.index("\nnamespace\n{\nstruct route_id_compare")
    state = src[start:src.index("\nbool\nSession::maybe_copy_midifile (", start)]
    # Keep before/after stamps outside each scoped lock. The Regions node
    # holds unattached regions, not the contents of the active playlists.
    markers = (
        ('child = node->add_child ("Sources");', 'const auto src_start = g_get_monotonic_time ();'),
        ('node->add_child_nocopy (*TriggerBox::get_custom_midi_binding_state());',
         'const auto src_end = g_get_monotonic_time ();'),
        ('child = node->add_child ("Regions");', 'const auto reg_start = g_get_monotonic_time ();'),
        ('if (!save_template) {\n\n\t\tnode->add_child_nocopy (_selection->get_state());',
         'const auto reg_end = g_get_monotonic_time ();'),
        ('child = node->add_child ("Routes");', 'const auto routes_start = g_get_monotonic_time ();'),
        ('_playlists->add_state (node, save_template, !only_used_assets);',
         'const auto lists_start = g_get_monotonic_time ();'),
        ('child = node->add_child ("RouteGroups");', 'const auto lists_end = g_get_monotonic_time ();'),
        ('return *node;', '''
        sources_us = src_end - src_start;
        regions_us = reg_end - reg_start;
        routes_us = lists_start - routes_start;
        playlists_us = lists_end - lists_start;
        ++state_calls;'''),
    )
    for anchor, stamp in markers:
        state = replace(state, anchor, stamp + "\n\t" + anchor)
    text = replace(timed_source(), 'static int pending_calls = 0;', '''
static int pending_calls = 0;
static thread_local gint64 sources_us, regions_us, routes_us, playlists_us;
static thread_local unsigned state_calls = 0;
''' + state)
    text = replace(text, 'const auto start_state = g_get_monotonic_time ();', '''
        const auto calls_before = state_calls;
        const auto start_state = g_get_monotonic_time ();''')
    text = replace(text, 'build_us = g_get_monotonic_time () - start_state;', '''
        build_us = g_get_monotonic_time () - start_state;
        if (state_calls != calls_before + 1) {
            throw std::runtime_error ("Expected exactly one instrumented Session::state");
        }''')
    return replace(text, '<< (after_destroy - before_destroy) << std::endl;', '''
        << (after_destroy - before_destroy) << ' ' << sources_us << ' '
        << regions_us << ' ' << routes_us << ' ' << playlists_us << std::endl;''')


def check_parts(row):
    try:
        elapsed = [int(row[k]) for k in parts]
        other = int(row["build_us"]) - sum(elapsed)
    except (ValueError, KeyError, TypeError) as err:
        raise ValueError(f"Missing or invalid Session::state timing {row}") from err
    if min(elapsed) < 0 or other < 0 or not elapsed[-1]:
        raise RuntimeError(f"Bad Session::state boundaries {row}")
    return other


def source_probe():
    # Copy the final snapshot after all measurements. Normal shutdown
    # removes Base.pending, so keep an independent copy to inspect.
    anchor = "measure (*session, std::stoi (argv[2]), std::stoi (argv[3]), peaks, std::stoi (argv[5]));"
    return experiment.replace_once(state_source(), anchor, anchor + '''
        std::ifstream input (session->path () + "/Base.pending", std::ios::binary);
        std::ofstream output ("final.xml", std::ios::binary);
        output << input.rdbuf ();
        output.close ();
        if (!output) throw std::runtime_error ("Failed to copy the last pending snapshot");
''')


def verify_sources(job, count, data):
    session = job / "Base"
    original = experiment.audio_state(session / "Base.ardour", count)
    if len({s[0] for s in original.sources.values()}) != count or len(original.sources) != count * 2:
        raise RuntimeError("Expected distinct stereo source names")
    saved = experiment.audio_state(job / "final.xml", count + len(data))
    experiment.verify_captures(session, original, saved, data)


def check_series(rows):
    if not rows:
        raise ValueError("Empty phase report")
    columns = base_columns + parts if any(k in rows[0] for k in parts) else base_columns
    runs = {}
    for row in rows:
        if set(row) != set(columns) or any(row[k] in (None, "") for k in columns):
            raise ValueError(f"Incomplete or unexpected timing fields {row}")
        count, seq, trial = (int(row[k]) for k in ("initial", "series", "trial"))
        run = runs.setdefault((count, seq), [])
        if not (0 <= seq < 4 and row["mode"] == ("dom", "stream", "stream", "dom")[seq]
                and trial == len(run) and int(row["regions_before"]) == count + trial
                and int(row["pending_calls"]) == 2 * (trial + 1)
                and int(row["frames"]) > 0 and int(row["xml_bytes"]) > 0):
            raise ValueError(f"Bad capture sequence {row}")
        run.append(trial)
        measured = [int(row[k]) for k in extra + ("write_us",)]
        if not (min(measured) >= 0 and 0 < sum(measured) <= int(row["save_us"]) <= int(row["total_us"])):
            raise ValueError(f"Bad save timings {row}")
    lengths = {len(run) for run in runs.values()}
    if len(runs) != 4 * len({n for n, seq in runs}) or len(lengths) != 1 or min(lengths) < 2:
        raise ValueError("Expected complete paired runs with warm-ups")


def summarize(rows):
    check_series(rows)
    keys = ("arm_us", "pass_us", "build_us", "write_us", "rename_us", "destroy_us", "save_us", "total_us")
    if rows and any(key in rows[0] for key in parts):
        rows = [dict(row, other_us=check_parts(row)) for row in rows]
        keys += parts + ("other_us",)
    for count in sorted(set(int(r["initial"]) for r in rows)):
        for mode in ("dom", "stream"):
            cases = [r for r in rows if int(r["initial"]) == count and r["mode"] == mode and int(r["trial"])]
            # Keep the original three-column output for the older phase series.
            short = len(cases) < 20 and "other_us" in cases[0]
            print(count, mode, "n =", len(cases), "p50 / max (ms)" if short else "p50 / p95 / max (ms)")
            qs = (0.50, 1) if short else (0.50, 0.95, 1)
            for key in keys:
                values = sorted(int(r[key]) / 1000 for r in cases)
                print(key, *(f"{values[math.ceil(q * len(values)) - 1]:.3f}" for q in qs))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--csv", type=Path, help="new file for raw microsecond timings")
    parser.add_argument("--report", type=Path, help="summarize an existing CSV without running the probe")
    parser.add_argument("--repeats", type=int, default=8)
    parser.add_argument("--state-parts", action="store_true", help="time sections within Session::state")
    sources = parser.add_mutually_exclusive_group()
    sources.add_argument("--distinct-sources", action="store_true",
                         help="1000 regions with individual stereo source names, also enables --state-parts")
    sources.add_argument("--independent-wavs", action="store_true",
                         help="1000 independent stereo files with distinct PCM, needs approx. 600 MiB of tmpfs")
    args = parser.parse_args()
    if args.report:
        with args.report.open(newline="") as fp:
            summarize(list(csv.DictReader(fp)))
        return
    if not args.csv or not 1 <= args.repeats <= 100:
        parser.error("Provide --csv and use 1–100 repeats")
    separate = args.distinct_sources or args.independent_wavs
    if separate:
        import source_fixture
        args.state_parts = True
        fixture = partial(source_fixture.make_fixture, independent=args.independent_wavs)
        experiment.isolated_source = source_probe
    else:
        fixture = experiment.stop.make_fixture
        experiment.isolated_source = state_source if args.state_parts else timed_source
    if args.state_parts:
        experiment.COLUMNS += parts
    rows = []
    with tempfile.TemporaryDirectory(prefix="pending-phases-") as tmp:
        work = Path(tmp).resolve()
        prefix = experiment.build(work)
        pcm = experiment.stop.test_pcm
        seed = pcm.seed_session(work, prefix / "bin", pcm.reference_audio()["24"])
        with args.csv.open("x", newline="") as fp:
            writer = csv.DictWriter(fp, fieldnames=experiment.COLUMNS, lineterminator="\n")
            writer.writeheader()
            for count in ((1000,) if separate else (1000, 10000)):
                for series, mode in enumerate(("dom", "stream", "stream", "dom")):
                    print(count, mode, series, flush=True)
                    with tempfile.TemporaryDirectory(dir=work) as folder:
                        job = Path(folder)
                        data = experiment.run_capture(work, prefix, seed, job, count, args.repeats, mode,
                                                      fixture=fixture)
                        if separate:
                            verify_sources(job, count, data)
                    for row in data:
                        timed = sum(row[k] for k in extra + ("write_us",))
                        if timed > row["save_us"] or row["destroy_us"] <= 0 or row["build_us"] <= 0:
                            raise RuntimeError(f"Bad phase boundaries {row}")
                        if args.state_parts:
                            check_parts(row)
                        result = dict(row, mode=mode, series=series)
                        writer.writerow(result)
                        rows.append(result)
                    fp.flush()
    summarize(rows)


if __name__ == "__main__":
    main()
