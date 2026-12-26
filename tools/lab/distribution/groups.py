#!/usr/bin/python3 -I
# SPDX-License-Identifier: GPL-3.0-or-later
"""Plan yabridge groups from one explicit JSON inventory on stdin. Python 3.11+."""
import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import os
import re
import sys
import tomllib
import unicodedata


FORMATS = {".so": "vst2", ".vst3": "vst3", ".clap": "clap"}
MODES = ("auto", "isolated", "shared")
BOOL_OPTIONS = {"hide_daw", "editor_force_dnd", "editor_disable_host_scaling",
                "disable_pipes", "vst3_prefer_32bit"}
MAX_INPUT = 4 * 1024 * 1024
MAX_INSTANCES = 16


def require(ok, message):
    if not ok:
        raise ValueError(message)


def fields(obj, required, optional=()):
    require(type(obj) is dict, "expected a JSON object")
    missing = set(required) - obj.keys()
    extra = obj.keys() - set(required) - set(optional)
    require(not missing and not extra, f"missing {sorted(missing)!r}, unknown {sorted(extra)!r}")


def integer(n, low, high):
    require(type(n) is int and low <= n <= high, f"expected integer {low}..{high}")
    return n


def text(s):
    require(type(s) is str and 0 < len(s) <= 4095 and s == s.strip() and
            not any(unicodedata.category(c) in {"Cc", "Cf", "Cs", "Zl", "Zp"} for c in s),
            "expected nonempty text without control characters or outer whitespace")
    return s


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def plugin_format(path):
    # yabridge accepts a glob matching a parent directory too. Do not rely on
    # shell quoting or on any particular glob implementation's escape syntax.
    parts = text(path).split("/")
    require(not re.match(r"^[A-Za-z]:", path) and not set(path).intersection("*?[]{}\\")
            and not re.search(r"[@!+]\(", path)
            and len(path.encode()) <= 4095 and all(
                part and part not in {".", ".."} and len(part.encode()) <= 255
                for part in parts), f"unsafe relative wrapper path {path!r}")
    require(not any(p.lower().endswith(tuple(FORMATS)) for p in parts[:-1]),
            f"nested plugin or VST3 implementation path {path!r}")
    for suffix, fmt in FORMATS.items():
        if parts[-1].endswith(suffix) and len(parts[-1]) > len(suffix):
            return fmt
    raise ValueError(f"expected a .so file, .vst3 bundle or .clap file: {path!r}")


def validate_plugins(plugins):
    require(type(plugins) is dict and 1 <= len(plugins) <= 4096, "expected 1..4096 plugins")
    seen = set()
    for path, spec in plugins.items():
        fmt = plugin_format(path)
        key = unicodedata.normalize("NFC", path.casefold())
        require(key not in seen, f"ambiguous wrapper spelling {path!r}")
        seen.add(key)
        fields(spec, ("runtime", "prefix", "bitness", "build"), ("mode", "options", "conflicts"))
        for name in ("runtime", "prefix", "build"):
            text(spec[name])
        require(type(spec["bitness"]) is int and spec["bitness"] in (32, 64), "expected bitness 32 or 64")
        require(spec.get("mode", "auto") in MODES, "invalid plugin mode")
        conflicts = spec.get("conflicts", [])
        require(type(conflicts) is list and all(text(p) in plugins and p != path for p in conflicts),
                f"unknown conflict for {path!r}")
        options = spec.get("options", {})
        fields(options, (), BOOL_OPTIONS | {"frame_rate"})
        for name, value in options.items():
            if name == "frame_rate":
                integer(value, 1, 240)
            else:
                require(type(value) is bool, f"expected boolean for {name}")
        if "vst3_prefer_32bit" in options:
            require(fmt == "vst3" and (not options["vst3_prefer_32bit"] or spec["bitness"] == 32),
                    "vst3_prefer_32bit conflicts with format or declared bitness")
        if "editor_disable_host_scaling" in options:
            require(fmt != "vst2", "editor_disable_host_scaling requires VST3 or CLAP")


def signature(data, name, chain):
    # Bind evidence to a deployment and exact ordered load, including repeats.
    # A policy change alone does not invalidate a physical measurement.
    members = chain["members"]
    inventory = {p: {k: v for k, v in data["plugins"][p].items() if k not in ("mode", "conflicts")}
                 for p in set(members)}
    payload = [data["version"], data["root_id"], data["host"], name, chain["rate"],
               chain["block"], members, inventory]
    return hashlib.sha256(json.dumps(payload, sort_keys=True, ensure_ascii=False,
                                     separators=(",", ":")).encode()).hexdigest()


def measure(evidence, expected):
    if evidence is None:
        return "missing"
    fields(evidence, ("signature", "runs"))
    require(re.fullmatch("[0-9a-f]{64}", text(evidence["signature"])), "invalid measurement signature")
    runs = evidence["runs"]
    require(type(runs) is list and len(runs) <= 100, "expected up to 100 paired runs")
    clean = cpu = memory = True
    for run in runs:
        fields(run, ("isolated", "shared"))
        a, b = run["isolated"], run["shared"]
        for metrics in (a, b):
            fields(metrics, ("cpu_us", "rss_kib", "p99_us", "xruns"))
            for key, n in metrics.items():
                integer(n, 0 if key == "xruns" else 1, 2**63 - 1)
        clean = clean and not (a["xruns"] or b["xruns"]) and all(
            b[k] <= a[k] for k in ("cpu_us", "rss_kib", "p99_us"))
        cpu = cpu and b["cpu_us"] * 100 <= a["cpu_us"] * 95
        memory = memory and b["rss_kib"] * 100 <= a["rss_kib"] * 95
    if evidence["signature"] != expected:
        return "stale"
    if len(runs) < 3:
        return "insufficient"
    if not clean:
        return "regression-or-xrun"
    return "saving" if cpu or memory else "no-consistent-saving"


@dataclass(frozen=True)
class Plan:
    toml: str
    signatures: dict
    reasons: dict
    blocked: tuple


def plan(data):
    fields(data, ("version", "root_id", "host", "plugins", "chains"), ("max_instances",))
    integer(data["version"], 1, 1)
    text(data["root_id"])
    text(data["host"])
    limit = integer(data.get("max_instances", 4), 2, MAX_INSTANCES)
    plugins, chains = data["plugins"], data["chains"]
    validate_plugins(plugins)
    require(type(chains) is dict and len(chains) <= 4096, "expected a table of chains")
    usage = Counter()
    for name, chain in chains.items():
        text(name)
        fields(chain, ("members", "rate", "block", "compatible"), ("mode", "evidence"))
        require(chain.get("mode", "auto") in MODES, "invalid chain mode")
        require(type(chain["compatible"]) is bool, "expected compatibility verdict")
        integer(chain["rate"], 1, 768000)
        integer(chain["block"], 1, 65536)
        members = chain["members"]
        require(type(members) is list and members and all(text(p) in plugins for p in members),
                f"empty or unknown members in {name!r}")
        usage.update(set(members))

    groups = dict.fromkeys(plugins, "")
    signatures, reasons, blocked = {}, {}, []
    lines = ["# DAW Lab / yabridge plan v1"]
    for name, chain in sorted(chains.items()):
        members = chain["members"]
        paths = set(members)
        specs = [plugins[p] for p in paths]
        modes = {chain.get("mode", "auto"), *(p.get("mode", "auto") for p in specs)}
        hosts = {(p["runtime"], p["bitness"], p["prefix"]) for p in specs}
        # A repeated VST3/CLAP module already shares a process. The safety
        # limit still counts every instance exposed to the same failure.
        processes = sum(n if plugin_format(p) == "vst2" else 1 for p, n in Counter(members).items())
        digest = signatures[name] = signature(data, name, chain)
        result = measure(chain.get("evidence"), digest)
        if "isolated" in modes:
            result = "manual-isolation"
        elif not chain["compatible"] or any(paths.intersection(p.get("conflicts", [])) for p in specs):
            result = "conflict"
        elif any(usage[p] > 1 for p in paths):
            result = "multiple-workloads"
        elif len(hosts) > 1:
            result = "incompatible-hosts"
        elif len({p.get("options", {}).get("frame_rate", 60) for p in specs}) > 1:
            result = "different-frame-rates"
        elif len(members) > limit:
            result = "instance-limit"
        elif processes < 2:
            result = "single-process"

        if result == "saving":
            for path in paths:
                groups[path] = "dawlab-" + digest[:24]
        elif "shared" in modes or result in ("missing", "stale", "insufficient"):
            blocked.append(name)
        reasons[name] = result
        lines.append(f"# {name}: {result} instances={len(members)} baseline={processes} signature={digest}")
    for path, group in sorted(groups.items()):
        if not usage[path] and plugins[path].get("mode") == "shared":
            blocked.append(path)
        lines.extend(["", f"[{json.dumps(path, ensure_ascii=False)}]"])
        # yabridge 5.1.1 creates a real shared host named "" for group = "".
        # Only an absent key retains the ungrouped default.
        if group:
            lines.append(f'group = "{group}"')
        for key, value in sorted(plugins[path].get("options", {}).items()):
            lines.append(f"{key} = {json.dumps(value)}")
    output = "\n".join(lines) + "\n"
    expected = {p: {**spec.get("options", {}), **({"group": groups[p]} if groups[p] else {})}
                for p, spec in plugins.items()}
    require(tomllib.loads(output) == expected, "generated TOML does not match the plan")
    return Plan(output, signatures, reasons, tuple(blocked))


def write_new(proposal, filename):
    require(not proposal.blocked, f"incomplete or unsatisfied groups: {proposal.blocked!r}")
    require(re.fullmatch(r"[a-zA-Z0-9_-][a-zA-Z0-9_.-]*\.plan\.toml", filename),
            "choose a new NAME.plan.toml in the current staging directory")
    # Exclusive creation also rejects dangling symlinks. No directory creation,
    # reads of previous plans or modifications of live yabridge.toml files.
    fd = os.open(filename, os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW, 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(proposal.toml.encode("utf-8"))


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--write-plan", metavar="NAME.plan.toml",
                        help="create a new staging file instead of previewing on stdout")
    args = parser.parse_args()
    try:
        raw = sys.stdin.buffer.read(MAX_INPUT + 1)
        require(len(raw) <= MAX_INPUT, "inventory larger than 4 MiB")
        proposal = plan(json.loads(raw.decode("utf-8"), object_pairs_hook=unique))
        if args.write_plan is not None:
            write_new(proposal, args.write_plan)
        else:
            sys.stdout.buffer.write(proposal.toml.encode("utf-8"))
            if proposal.blocked:
                print(f"preview only, blocked: {proposal.blocked!r}", file=sys.stderr)
                return 2
    except (ValueError, OSError, RecursionError) as error:
        parser.error(str(error))
    return 0


if __name__ == "__main__":
    sys.exit(main())
