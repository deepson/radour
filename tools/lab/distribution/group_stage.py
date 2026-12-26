#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Review and stage a new revision of a private Windows VST profile. Never launch it."""
import argparse
from contextlib import ExitStack
import ctypes
import json
import os
from pathlib import Path
import re
import shutil
import stat
import sys
import tempfile
import tomllib

if not __package__:
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import host_evidence as he
else:
    from . import host_evidence as he

if not Path(__file__).with_name("profile_launch.py").is_file():
    launch = None
elif __package__:
    from . import profile_launch as launch
else:
    import profile_launch as launch

groups = he.groups
require = groups.require
SCAN = {"vst2": Path("home/.vst/yabridge"), "vst3": Path("home/.vst3/yabridge")}
PRIVATE = {"home", "config", "cache", "data", "state", "run", "tmp", "empty-bin"}
ProfileError = launch.vst.Problem if launch else ValueError


def directories(files, extra=()):
    result = {Path(p) for p in extra}
    for path in files:
        result.update(path.parents)
    return result - {Path(".")}


def check_tree(folder, files, extra=(), *, sealed=False):
    """Match exact names and literal link targets, without walking through a link."""
    dirs = directories(files, extra)
    remaining = set(files) | dirs
    pending = [Path(".")]
    while pending:
        parent = pending.pop()
        for path in (folder / parent).iterdir():
            rel = path.relative_to(folder)
            require(rel in remaining, f"unexpected profile entry: {rel}")
            remaining.remove(rel)
            info = path.lstat()
            require(info.st_uid == os.getuid(), f"foreign profile entry: {rel}")
            if rel in dirs:
                require(stat.S_ISDIR(info.st_mode) and not info.st_mode & 0o022,
                        f"unsafe directory: {rel}")
                if sealed:
                    launch.private(path)
                pending.append(rel)
            elif isinstance(files[rel], Path):
                require(stat.S_ISLNK(info.st_mode) and os.readlink(path) == str(files[rel]),
                        f"wrong link: {rel}")
            else:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1
                        and (not sealed or stat.S_IMODE(info.st_mode) == 0o600)
                        and not info.st_mode & 0o7022 and info.st_size == len(files[rel])
                        and path.read_bytes() == files[rel], f"changed file: {rel}")
    require(not remaining, "incomplete profile tree")


def route(target, roots):
    matches = [target.relative_to(root) for root in roots if root in target.parents]
    require(len(matches) == 1, "plugin outside declared source or ambiguous source")
    rel = matches[0]
    if rel.suffix.lower() == ".dll":
        name = rel.with_suffix(".so")
        return "vst2", name, name, name.with_suffix(".dll")
    require(rel.suffix == ".vst3", "only VST2/VST3 x86-64 profiles")
    if rel.parts[-3:-1] == ("Contents", "x86_64-win"):
        bundle = rel.parents[2]
        require(bundle.name == rel.name, "ambiguous VST3 bundle name")
    else:
        bundle = rel
    contents = bundle / "Contents"
    return ("vst3", bundle, contents / "x86_64-linux" / (bundle.stem + ".so"),
            contents / "x86_64-win" / bundle.name)


def inspect(root, source, checksum):
    """Derive identities from the approved sync revision, not from its evidence."""
    vst = launch.vst
    data, actual = launch.read_profile(source, checksum)
    require(data.get("root") == str(root) and data.get("profile") == str(source),
            "different installation or source")
    require("group_stage" not in data, "use the original isolated sync profile")
    require((source / "profile.json").stat().st_nlink == 1, "linked profile metadata")
    prefix = launch.path_of(data["environment"].get("WINEPREFIX"))
    require(not any(os.path.lexists(p / "profile.json") for p in source.parents),
            "nested profile revisions")
    require(not any(os.path.lexists(p / "yabridge.toml") for p in [source, *source.parents]),
            "inherited yabridge configuration")
    drive = prefix / "drive_c"
    require(type(data.get("sources")) is list and type(data.get("targets")) is list
            and 1 <= len(data["sources"]) <= 4096 and 1 <= len(data["targets"]) <= 4096, "invalid sync inventory")
    roots = [launch.path_of(p) for p in data["sources"]]
    for path in roots:
        require(drive in path.parents and path.is_dir()
                and path.relative_to(drive).parts[0].lower() != "windows", "unsafe VST source")

    ctl, lib, host = vst.bridge_files(root)
    bridge = vst.bridge_sources(lib, host)
    bridge_files = {Path(p.name): p for p in bridge}
    launch.private(source / "data")
    check_tree(launch.path_of(source / "data/yabridge"), bridge_files)
    files = {Path("data/yabridge") / name: target for name, target in bridge_files.items()}
    bridge_id = he.digest({str(p): vst.digest(p) for p in [ctl, *bridge]})
    loaders = {}
    plugins = {}
    scans = {}
    for value in data["targets"]:
        target = launch.path_of(value)
        kind, name, wrapper, link = route(target, roots)
        key = name.as_posix()
        require(key not in plugins and groups.plugin_format(key) == kind, "duplicate wrapper")
        require(target.stat().st_nlink == 1, "hard-linked plugin")
        for parent in target.parents:
            if parent == prefix:
                break
            require(not os.path.lexists(parent / "dosdevices"), "nested Wine prefix")
        if kind not in loaders:
            loader = lib / f"libyabridge-chainloader-{kind}.so"
            require(loader.stat().st_size <= launch.LIMIT, "oversize chainloader")
            loaders[kind] = loader.read_bytes()
        files[SCAN[kind] / wrapper] = loaders[kind]
        files[SCAN[kind] / link] = target
        scans[kind] = str(source / SCAN[kind])
        plugins[key] = dict(target=str(target), sha256=vst.digest(target))
    require(data.get("scan") == scans, "unexpected scan path")
    launch.private(source / "home")
    check_tree(source / "home", {p.relative_to("home"): v for p, v in files.items()
                                if p.parts[0] == "home"})

    # Reuse the independent-host policy. It also checks PE/ELF, controller links,
    # environment, Proton metadata, prefix separation, and the original revision.
    job, = launch.plan(root, [source], approvals={source: checksum})
    env = job["environment"]
    binary_ids = {env[k]: vst.digest(Path(env[k])) for k in ("WINELOADER", "WINESERVER")}
    runtime = "wine-" if "proton" not in data else "proton-"
    marker = prefix / vst.MARKER
    runtime += he.digest(dict(binaries=binary_ids, proton=data.get("proton"),
                              prefix_marker=vst.digest(marker) if marker.exists() else None))
    pin = he.digest(dict(profile=actual, plugins=plugins, bridge=bridge_id, runtime=runtime))
    inventory = dict(version=1, root_id=pin, host=bridge_id, chains={}, plugins={
        name: dict(build=he.digest(spec), runtime=runtime, prefix=str(prefix), bitness=64)
        for name, spec in plugins.items()})
    groups.validate_plugins(inventory["plugins"])
    return inventory, data, files


def review(bundle, inventory, dest):
    groups.fields(bundle, ("project", "evidence", "toml"))
    report, plan = he.evaluate(dict(project=bundle["project"], evidence=bundle["evidence"]))
    supplied = bundle["project"]["inventory"]
    for field in ("root_id", "host"):
        require(supplied[field] == inventory[field], "source revision or bridge changed")
    require(supplied["plugins"].keys() == inventory["plugins"].keys(), "different wrapper set")
    for path, spec in inventory["plugins"].items():
        require(all(supplied["plugins"][path][key] == value for key, value in spec.items()),
                f"unbound module, prefix or runtime: {path}")
    he.validate_toml(bundle["toml"], supplied, report["groups"])
    require(bundle["toml"] == plan.toml, "expected exact measured plan")
    token = he.digest(dict(schema=1, destination=str(dest), decision=report,
                           bundle_sha256=he.digest(bundle)))
    return dict(destination=str(dest), approval=token, decision=report,
                affected={k: supplied["chains"][k]["members"] for k in report["groups"]},
                warning="A shared host failure can interrupt every instance in its group.")


def add_rules(files, raw):
    # Each scan root is an independent TOML base. Retain the same group name
    # across formats, and never write an empty group for an independent module.
    rules = tomllib.loads(raw)
    for kind, location in SCAN.items():
        subset = {k: v for k, v in rules.items() if groups.plugin_format(k) == kind}
        if not subset:
            continue
        lines = []
        for name, options in subset.items():
            lines.append("[" + json.dumps(name, ensure_ascii=False) + "]")
            lines.extend(f"{k} = {json.dumps(v)}" for k, v in options.items())
            lines.append("")
        text = "\n".join(lines)
        require(he.canonical(tomllib.loads(text)) == he.canonical(subset), "TOML split mismatch")
        files[location / "yabridge.toml"] = text.encode()


def revision(files, data, dest, bundle, approval):
    result = files.copy()
    add_rules(result, bundle["toml"])
    # Do not import the source's home, caches, controller config, logs or reports.
    meta = {k: data[k] for k in ("root", "sources", "targets", "plugins", "environment",
                                 "prepend_path", "proton", "runtime_files_sha256") if k in data}
    meta.update(profile=str(dest), XDG_CONFIG_HOME=str(dest / "config"),
                XDG_DATA_HOME=str(dest / "data"),
                scan={k: str(dest / SCAN[k]) for k in data["scan"]},
                group_stage=dict(schema=1, source=data["profile"], approval=approval))
    result[Path("profile.json")] = he.canonical(meta) + b"\n"
    return result


def publish(dest, files, recheck):
    """Build privately, then publish the whole directory without replacing any name."""
    rename = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    require(rename is not None and shutil.rmtree.avoids_symlink_attacks,
            "need Linux renameat2 and fd-based cleanup")
    scratch = Path(tempfile.mkdtemp(prefix=".group-stage-", dir=dest.parent))
    created = scratch.lstat()
    try:
        for folder in sorted(directories(files, PRIVATE)):
            (scratch / folder).mkdir(mode=0o700)
        for name, content in files.items():
            path = scratch / name
            if isinstance(content, Path):
                path.symlink_to(content)
            else:
                with path.open("xb") as stream:
                    stream.write(content)
                path.chmod(0o600)
        recheck()
        launch.private(scratch)
        require(os.path.samestat(created, scratch.lstat()), "replaced staging folder")
        check_tree(scratch, files, PRIVATE, sealed=True)
        # AT_FDCWD, RENAME_NOREPLACE. Path.rename could replace an empty directory.
        if rename(-100, os.fsencode(scratch), -100, os.fsencode(dest), 1):
            error = ctypes.get_errno()
            raise OSError(error, os.strerror(error))
    except BaseException:
        if os.path.lexists(scratch) and os.path.samestat(created, scratch.lstat()):
            shutil.rmtree(scratch)
        raise


def process(args, bundle=None):
    require(launch is not None and he.rt_compare is not None,
            "need adjacent windows_vst, profile_launch, groups, rt_compare and host_evidence")
    require(he.rt_compare.digest(args.sha256), "expected trusted source profile SHA-256")
    root, source = map(launch.path_of, (args.root, args.source))
    launch.private(source.parent)
    require(args.stage == (args.accept_shared_failure is not None),
            "stage requires explicit risk acceptance")
    with ExitStack() as stack:
        launch.lock(stack, source.parent)
        launch.lock(stack, source)
        data, _ = launch.read_profile(source, args.sha256)
        launch.lock(stack, launch.path_of(data["environment"].get("WINEPREFIX")))
        inventory, data, files = inspect(root, source, args.sha256)
        pin = inventory["root_id"]
        result = dict(schema=1, source=str(source), source_pin=pin, activated=False)
        if args.rollback is not None:
            require(pin == args.rollback, "original isolated revision changed")
            return dict(result, action="select_original", sha256=args.sha256, scan=data["scan"])
        if not (args.stage or args.review or args.verify is not None):
            return dict(result, action="inspect", inventory=inventory, evidence="none")
        require(args.revision and re.fullmatch(r"stage-[A-Za-z0-9_-]{1,64}", args.revision),
                "choose a new stage-NAME sibling revision")
        dest = source.parent / args.revision
        require(dest != source, "cannot replace source")
        if args.verify is None:
            require(not os.path.lexists(dest), "revision already exists")
        details = review(bundle, inventory, dest)
        result.update(details)
        if args.review:
            return dict(result, action="review")
        approval = details["approval"]
        require((args.accept_shared_failure if args.stage else args.verify) == approval,
                "review token does not match this revision")
        expected = revision(files, data, dest, bundle, approval)
        if args.stage:
            def unchanged():
                require(inspect(root, source, args.sha256) == (inventory, data, files),
                        "source changed during staging")

            publish(dest, expected, unchanged)
        launch.private(dest)
        check_tree(dest, expected, PRIVATE, sealed=True)
        return dict(result, action="staged" if args.stage else "verified",
                    sha256=launch.vst.digest(dest / "profile.json"))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--root", required=True)
    parser.add_argument("--source", required=True)
    parser.add_argument("--sha256", required=True, help="trusted source profile.json SHA-256")
    parser.add_argument("--revision", metavar="stage-NAME")
    parser.add_argument("--accept-shared-failure", metavar="APPROVAL")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--review", action="store_true")
    modes.add_argument("--stage", action="store_true")
    modes.add_argument("--verify", metavar="APPROVAL")
    modes.add_argument("--rollback", metavar="SOURCE_PIN")
    args = parser.parse_args(argv)
    if args.stage != (args.accept_shared_failure is not None):
        parser.error("--stage and --accept-shared-failure APPROVAL must be used together")
    try:
        bundle = None
        if args.review or args.stage or args.verify is not None:
            raw = sys.stdin.buffer.read(he.MAX_INPUT + 1)
            require(len(raw) <= he.MAX_INPUT, "oversize review")
            bundle = json.loads(raw.decode("utf-8"), object_pairs_hook=groups.unique)
        result = process(args, bundle)
    except (OSError, ValueError, TypeError, RuntimeError, ProfileError) as error:
        parser.error(str(error))
    sys.stdout.buffer.write(he.canonical(result) + b"\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
