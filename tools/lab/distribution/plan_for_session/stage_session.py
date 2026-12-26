#!/usr/bin/python3 -IB
# SPDX-License-Identifier: GPL-3.0-or-later
"""Проверить и подготовить неактивную тестовую ревизию одного снимка. Ничего не запускает."""
import argparse
import os
from pathlib import Path
import re
import sys

if __package__ and "." in __package__:
    from . import plan
    from .. import group_stage as stage
else:
    here = Path(__file__).resolve().parent
    sys.path[:0] = [str(here), str(here.parent)]
    import plan
    import group_stage as stage

h, check = stage.he, stage.require


def backend(args, bundle=None, **options):
    params = dict(root=args.root, source=args.source, sha256=args.sha256, revision=args.revision,
                  review=False, stage=False, verify=None, rollback=None, accept_shared_failure=None)
    return stage.process(argparse.Namespace(**{**params, **options}), bundle)


def build_files(root):
    """Fingerprint the selected distribution, including the case without a standalone host."""
    launch = stage.launch
    vst = launch.vst
    host = root / launch.HOST
    folder = vst.plain(host.parent)
    files = {}
    if os.path.lexists(host):
        files[launch.HOST] = vst.digest(vst.elf(host, True))
    versions = sorted(p for p in folder.iterdir() if re.fullmatch(r"ardour-[0-9][0-9a-zA-Z.+_-]*", p.name))
    check(len(versions) <= 1, "Неоднозначная версия Ardour")
    if versions:
        exe, = versions
        files[str(exe.relative_to(root))] = vst.digest(vst.elf(exe, True))
        engine = (folder / "libardour.so.3").resolve(strict=True)
        check(engine.parent == folder and re.fullmatch(r"libardour\.so\.3(?:\.[0-9]+)*", engine.name),
              "Библиотека движка вне поставки")
        files[str(engine.relative_to(root))] = vst.digest(vst.elf(engine))
    check(files, "Не найдено ни приложения Ardour, ни отдельного хоста")
    for name in ("SHA256SUMS", "bin/ardour9", "bin/ardour9-lua", "lib/ardour9/luasession",
                 "lib/ardour9/ardour-vst-scanner", "lib/ardour9/ardour-vst3-scanner",
                 "lib/ardour9/backends/libdummy_audiobackend.so"):
        path = root / name
        if name == "bin/ardour9" and path.is_symlink():
            check(path.readlink() == Path("../start.sh") and path.resolve(strict=True) == root / "start.sh",
                  "Ссылка запуска указывает за пределы ожидаемого комплекта")
            files["bin/ardour9 -> ../start.sh"] = vst.digest(vst.plain(root / "start.sh"))
        elif os.path.lexists(path):
            files[name] = vst.digest(vst.plain(path))
    return files


def environment(args, original):
    """Acquire before trials. Include the native profile host missing from the bridge identity."""
    launch = stage.launch
    vst = launch.vst
    conditions = plan.decode(plan.read(args.conditions, args.conditions_sha256))
    check(type(conditions) is dict and conditions, "Нужен непустой JSON с условиями стенда")
    h.canonical(conditions)  # Reject non-finite numbers even in ancillary observations.
    build = build_files(args.root)
    source, _ = launch.read_profile(args.source, args.sha256)
    prefix = launch.path_of(source["environment"]["WINEPREFIX"])
    registry = {name: vst.digest(prefix / name) for name in ("system.reg", "user.reg", "userdef.reg")
                if os.path.lexists(prefix / name)}
    runtime = source.get("runtime_files_sha256")
    check(isinstance(runtime, dict) and runtime and hasattr(vst, "runtime_pins"),
          "Нужна версия профиля с проверкой файлов среды")
    scripts = [__file__, plan.__file__, plan.session_graph.__file__, plan.strategy.__file__,
               stage.__file__, h.__file__, h.groups.__file__, h.rt_compare.__file__,
               launch.__file__, vst.__file__]
    tools = {Path(file).name: vst.digest(Path(file)) for file in scripts}
    return dict(schema=1, source_pin=original["source_pin"], profile_sha256=args.sha256,
                conditions_sha256=args.conditions_sha256, build_sha256=build,
                prefix_registry_sha256=registry, runtime_files_sha256=runtime, tools_sha256=tools)


def describe(args):
    original = backend(args)
    identity = environment(args, original)
    return dict(original, environment=identity, environment_sha256=h.digest(identity), launch_authorized=False)


def evaluate(args):
    check(args.transport == "stopped", "Нужна остановка транспорта без записи и мониторинга")
    check(args.revision and re.fullmatch(r"stage-[A-Za-z0-9_-]{1,64}", args.revision),
          "Укажите новую ревизию stage-NAME")
    check(args.project and args.confirm and args.evidence and args.evidence_sha256 and args.snapshot,
          "Нужны проект, измерения, их подтверждённые SHA-256 и имя снимка")
    source = describe(args)
    project = plan.decode(plan.read(args.project, args.confirm))
    evidence = plan.decode(plan.read(args.evidence, args.evidence_sha256, h.MAX_INPUT))
    result = plan.decide(args.project, args.confirm, evidence, transport=args.transport)
    check(result["decision"] == "recommend", "Нет допуска проекта. " + " ".join(result["problems"]))
    check(project["profile"]["environment_sha256"] == source["environment_sha256"],
          "После измерений изменились хост, профиль, условия или код проверки")
    check(args.snapshot in result["snapshots"], "Неизвестный снимок")
    # Group names contain the graph fingerprint. Never substitute another snapshot's
    # TOML, even if the partition of paths is the same across the entire project.
    measured = evidence["snapshots"][args.snapshot]["bundle"]
    _, proposal = h.evaluate(measured)
    bundle = dict(measured, toml=proposal.toml)
    destination = args.source.parent / args.revision
    check(destination != args.source, "Нельзя заменить исходный профиль")
    selected = stage.review(bundle, source["inventory"], destination)
    check(sorted(selected["affected"].values()) == result["recommended_paths"],
          "Группы отличаются от общего решения по снимкам")
    files = {}
    stage.add_rules(files, proposal.toml)
    scope = dict(schema=1, action="accept_shared_failure", source=str(args.source),
                 source_pin=source["source_pin"], destination=str(destination),
                 environment_sha256=source["environment_sha256"], project_sha256=args.confirm,
                 snapshot=args.snapshot, snapshot_sha256=project["snapshots"][args.snapshot],
                 evidence_sha256=args.evidence_sha256, recommendation_sha256=h.digest(result),
                 stage_approval=selected["approval"])
    preview = dict(activated=False, launch_authorized=False, source_pin=source["source_pin"],
                   standalone_host_present=stage.launch.HOST in source["environment"]["build_sha256"],
                   destination=str(destination),
                   snapshot=args.snapshot, snapshot_sha256=scope["snapshot_sha256"],
                   environment_sha256=scope["environment_sha256"], project_sha256=args.confirm,
                   evidence_sha256=args.evidence_sha256, groups=result["recommended_paths"],
                   rules={str(p): raw.decode("utf-8") for p, raw in files.items()},
                   warning="Отказ общего хоста прервёт все вставки одной группы. Только для выбранного снимка.",
                   approval=h.digest(scope))
    return preview, bundle, selected["approval"]


def process(args):
    check(stage.launch is not None and h.rt_compare is not None,
          "Нужны смежные модули интегрированной поставки, включая profile_launch и rt_compare")
    check(args.stage == (args.accept_shared_failure is not None),
          "Для формирования нужны --stage и отдельное --accept-shared-failure с кодом просмотра")
    if args.rollback is not None:
        # The original is independently pinned. Never require a working staged
        # directory, a recent measurement or an intact session to select it.
        return dict(backend(args, rollback=args.rollback), launch_authorized=False)
    check(args.conditions and args.conditions_sha256, "Нужны файл условий измерений и его подтверждённый SHA-256")
    if args.describe:
        return describe(args)
    preview, bundle, approval = evaluate(args)
    if not args.stage and args.verify is None:
        checked = backend(args, bundle, review=True)
        check(checked["approval"] == approval, "Ревизия изменилась во время просмотра")
        return dict(preview, action="preview")
    if args.stage:
        check(args.accept_shared_failure == preview["approval"],
              "Нет подтверждения именно этой ревизии, снимка и измерений")
        staged = backend(args, bundle, stage=True, accept_shared_failure=approval)
    else:
        staged = None
    # group_stage rechecks the source under lock before atomic publication.
    # Check the external inputs again before issuing ANY session receipt.
    after, _, _ = evaluate(args)
    check(h.canonical(preview) == h.canonical(after), "Условия изменились во время проверки")
    verified = backend(args, bundle, verify=approval)
    check(staged is None or verified["sha256"] == staged["sha256"], "Каталог изменился после формирования")
    metadata, _ = stage.launch.read_profile(Path(verified["destination"]), verified["sha256"])
    original, _ = stage.launch.read_profile(args.source, args.sha256)
    check(metadata.get("runtime_files_sha256") == original["runtime_files_sha256"],
          "Ревизия потеряла контрольные суммы среды")
    receipt = h.digest(dict(schema=1, approval=preview["approval"], staged_profile=verified["sha256"]))
    check(args.stage or args.verify == receipt, "Нужна квитанция сформированного каталога")
    return dict(preview, action="staged" if args.stage else "verified",
                receipt=receipt, profile_sha256=verified["sha256"])


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--root", type=Path, required=True)
    cli.add_argument("--source", type=Path, required=True)
    cli.add_argument("--sha256", required=True, help="подтверждённый SHA-256 исходного profile.json")
    cli.add_argument("--conditions", type=Path, help="внешнее описание условий стенда в JSON")
    cli.add_argument("--conditions-sha256", help="подтверждённый отпечаток описания условий")
    cli.add_argument("--project", type=Path)
    cli.add_argument("--confirm", help="подтверждённый SHA-256 описания проекта")
    cli.add_argument("--evidence", type=Path)
    cli.add_argument("--evidence-sha256")
    cli.add_argument("--snapshot", help="имя файла из списка снимков проекта")
    cli.add_argument("--transport", choices=("stopped", "playing", "armed", "recording", "monitoring"))
    cli.add_argument("--revision", metavar="stage-NAME")
    cli.add_argument("--accept-shared-failure", metavar="APPROVAL")
    modes = cli.add_mutually_exclusive_group()
    modes.add_argument("--describe", action="store_true", help="получить отпечатки перед измерениями")
    modes.add_argument("--preview", action="store_true", help="посмотреть правила без записи (по умолчанию)")
    modes.add_argument("--stage", action="store_true", help="сформировать отдельный каталог")
    modes.add_argument("--verify", metavar="RECEIPT", help="снова проверить каталог и все исходные данные")
    modes.add_argument("--rollback", metavar="SOURCE_PIN", help="проверить выбор исходной ревизии без удаления")
    try:
        result = process(cli.parse_args(argv))
    except (ValueError, KeyError, TypeError, AttributeError, OSError, RuntimeError,
            plan.ParseError, stage.ProfileError) as exc:
        cli.error(f"Нет допуска. {exc}")
    print(h.canonical(result).decode("utf-8"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
