#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Validate measured host trials for a project. No plugin discovery or installation."""
import argparse
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import sys
import tomllib

if __package__:
    from . import groups
else:
    # Also support python -I -S, with dependencies from this distribution only.
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import groups

if not Path(__file__).with_name("rt_compare.py").is_file():
    rt_compare = None
elif __package__:
    from . import rt_compare
else:
    import rt_compare


MAX_INPUT = 128 * 1024 * 1024
BASE = {"audio", "automation", "gui", "state", "pdc", "routing", "host_mode"}
EXTRA = {"sidechain", "midi", "multi_bus", "transport", "offline"}
require = groups.require


def canonical(obj):
    # JSON type identity matters, e.g. true and 1 compare equal in Python.
    return json.dumps(obj, ensure_ascii=False, sort_keys=True, separators=(",", ":"),
                      allow_nan=False).encode("utf-8")


def digest(obj):
    return hashlib.sha256(canonical(obj)).hexdigest()


def schedule(graph, chain):
    groups.fields(graph, ("graph_sha256", "features", "checks", "pairs"))
    require(rt_compare.digest(graph["graph_sha256"]), "invalid graph digest")
    extra = graph["features"]
    require(type(extra) is list and all(type(f) is str and f in EXTRA for f in extra)
            and len(set(extra)) == len(extra), "unsupported or duplicate graph feature")
    paths = set(chain["members"])
    groups.fields(graph["checks"], paths)
    for path in paths:
        checks = graph["checks"][path]
        groups.fields(checks, BASE | set(extra))
        require(all(ok is True for ok in checks.values()), "unverified host feature")
    groups.fields(graph["pairs"], ("open", "closed"))
    planned = {}
    for gui, numbers in graph["pairs"].items():
        require(type(numbers) is list and len(numbers) >= 5, "need five pairs per GUI condition")
        for number in numbers:
            require(rt_compare.number(number) and number not in planned, "invalid or repeated pair")
            planned[number] = gui
    require(len(planned) <= 100, "groups accepts up to 100 pairs")
    return planned


def manifests(project):
    require(rt_compare is not None, "missing adjacent rt_compare.py from lab/inserts")
    groups.fields(project, ("schema_version", "inventory", "environment_sha256", "graphs"))
    groups.integer(project["schema_version"], 1, 1)
    require(rt_compare.digest(project["environment_sha256"]), "invalid environment digest")
    inventory = project["inventory"]
    initial = groups.plan(inventory)
    graphs = project["graphs"]
    require(type(graphs) is dict and graphs, "missing graph selection")
    require(graphs.keys() <= inventory["chains"].keys(), "unknown graph")
    # A changed neighbouring workload can affect the measurements too.
    project_hash = digest(project)
    result = {}
    for name, chain in inventory["chains"].items():
        require("evidence" not in chain, "legacy evidence is not admitted")
        if name not in graphs:
            require(chain.get("mode") == "isolated" and name not in initial.blocked,
                    "unmeasured chain must be explicitly isolated")
            continue
        # The planner returns missing only for an otherwise eligible chain.
        require(initial.reasons[name] == "missing", f"{name}: {initial.reasons[name]}")
        graph = graphs[name]
        schedule(graph, chain)
        result[name] = digest(dict(schema_version=1, signature=initial.signatures[name],
                                   project_sha256=project_hash))
    return result


def metrics(run, resource):
    require(resource["run_sha256"] == digest(run), "resource sample belongs to another run")
    cpu = groups.integer(resource["cpu_us"], 1, 2**63 - 1)
    rss = groups.integer(resource["rss_kib"], 1, 2**63 - 1)
    p99 = rt_compare.quantile(run, 990)
    return dict(cpu_us=cpu, rss_kib=rss, p99_us=(p99 + 999) // 1000, xruns=run["xruns"])


def evidence(bundle, chain, graph, manifest, runtime):
    groups.fields(bundle, ("trials", "report", "resources"))
    trials = bundle["trials"]
    report = rt_compare.compare(trials)
    require(canonical(report) == canonical(bundle["report"]), "rt_compare report mismatch")
    profiles = {"A": dict(runtime=runtime, host_mode="isolated"),
                "B": dict(runtime=runtime, host_mode="shared")}
    require(report["profiles"] == profiles and report["factor"] == "host_mode",
            "expected isolated to shared on the project runtime")
    require(report["source"] == "measured", "simulation only")
    require(not report["issues"] and report["recommendation"] == "consider_B_for_validation",
            f"rt_compare rejected: {report['issues']}")
    require(report["consistent_resource_gain"] is True, "no consistent PSS and process saving")

    planned = schedule(graph, chain)
    require(report["pairs"] == len(planned), "incomplete planned series")
    resources = {}
    require(type(bundle["resources"]) is list, "expected resource rows")
    for item in bundle["resources"]:
        groups.fields(item, ("pair", "side", "run_sha256", "cpu_us", "rss_kib"))
        require(rt_compare.number(item["pair"]) and item["side"] in ("A", "B"),
                "invalid resource key")
        key = item["pair"], item["side"]
        require(key not in resources, "duplicate resource key")
        resources[key] = item

    rows = {}
    references = set()
    for run in trials["runs"]:
        pair, side = run["pair"], run["side"]
        expected = dict(gui=planned.get(pair), manifest_sha256=manifest,
                        sample_rate=chain["rate"], block_size=chain["block"],
                        instances=len(chain["members"]))
        require(run["conditions"] == expected, "different manifest, graph, GUI or exposure")
        # rt_compare checks these within each GUI cohort. Require one workload across both.
        references.add((run["pcm_sha256"], run["state_sha256"], run["cycles"],
                        run["resource_samples"]))
        resource = resources.pop((pair, side), None)
        require(resource is not None, "missing CPU/RSS measurement")
        rows[pair, side] = run, metrics(run, resource)
    require(not resources and len(references) == 1, "extra measurements or unstable reference")

    runs = []
    for pair in sorted(planned):
        a, left = rows[pair, "A"]
        b, right = rows[pair, "B"]
        # Neither the microsecond rounding in groups nor p99.9 detects every p99 loss.
        require(rt_compare.quantile(b, 990) <= rt_compare.quantile(a, 990), "worse p99")
        runs.append(dict(isolated=left, shared=right))
    return runs


def validate_toml(raw, inventory, accepted):
    require(type(raw) is str, "expected TOML text")
    actual = tomllib.loads(raw)
    for options in actual.values():
        if isinstance(options, dict) and "group" in options:
            name = options["group"]
            require(type(name) is str and name.strip(), "dangerous empty yabridge group")
    expected = {p: dict(spec.get("options", {})) for p, spec in inventory["plugins"].items()}
    require(len(set(accepted.values())) == len(accepted), "group name collision")
    for name, group in accepted.items():
        for path in inventory["chains"][name]["members"]:
            expected[path]["group"] = group
    require(canonical(actual) == canonical(expected), "TOML differs from measured project")


def evaluate(data):
    groups.fields(data, ("project", "evidence"))
    project = data["project"]
    ids = manifests(project)
    groups.fields(data["evidence"], ids)
    inventory = deepcopy(project["inventory"])
    accepted = {}
    for name, manifest in ids.items():
        chain = inventory["chains"][name]
        runtime = inventory["plugins"][chain["members"][0]]["runtime"]
        signature = groups.signature(inventory, name, chain)
        runs = evidence(data["evidence"][name], chain, project["graphs"][name], manifest, runtime)
        chain["evidence"] = dict(signature=signature, runs=runs)
        accepted[name] = "dawlab-" + signature[:24]
    plan = groups.plan(inventory)
    require(not plan.blocked, "unsatisfied sharing request")
    for name in ids:
        require(plan.reasons[name] == "saving", f"{name}: {plan.reasons[name]}")
    validate_toml(plan.toml, inventory, accepted)
    result = dict(schema_version=1, decision="project_candidate", manifests=ids, groups=accepted,
                  toml_sha256=hashlib.sha256(plan.toml.encode()).hexdigest())
    return result, plan


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    options = parser.add_mutually_exclusive_group()
    options.add_argument("--manifests", action="store_true", help="hash project before measurement")
    options.add_argument("--write-plan", metavar="NAME.plan.toml", help="create new staging plan only")
    options.add_argument("--check-plan", action="store_true", help="also validate supplied TOML text")
    args = parser.parse_args()
    try:
        raw = sys.stdin.buffer.read(MAX_INPUT + 1)
        require(len(raw) <= MAX_INPUT, "input exceeds 128 MiB")
        data = json.loads(raw.decode("utf-8"), object_pairs_hook=groups.unique)
        if args.manifests:
            report = dict(manifests=manifests(data))
        else:
            if args.check_plan:
                groups.fields(data, ("project", "evidence", "toml"))
                candidate = data.pop("toml")
            report, plan = evaluate(data)
            if args.check_plan:
                validate_toml(candidate, data["project"]["inventory"], report["groups"])
                require(candidate == plan.toml, "expected the exact generated plan")
            if args.write_plan is not None:
                groups.write_new(plan, args.write_plan)
        sys.stdout.buffer.write(canonical(report) + b"\n")
    except (ValueError, TypeError, RecursionError, OSError) as exc:
        parser.error(str(exc))
    return 0


if __name__ == "__main__":
    sys.exit(main())
