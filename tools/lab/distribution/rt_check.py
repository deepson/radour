#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Оценить условия для низкой задержки в Linux без запуска Wine, DAW и плагинов."""
import argparse
import gzip
import json
import os
import re
import resource
import stat
import zlib

# From available_{sample_rates,buffer_sizes} in the Dummy and ALSA backends.
# ALSA filters these candidates against the device. Never probe hardware here.
RATES = (8000, 22050, 24000, 44100, 48000, 88200, 96000, 176400, 192000)
BLOCKS = (4, 8, 16, 32, 64, 128, 131, 256, 512, 1024, 1031, 2048, 4096, 8192)
ALSA_BLOCKS = (32, 64, 128, 256, 512, 1024, 2048, 4096, 8192)
CONFIG = ("PREEMPT_RT", "PREEMPT", "PREEMPT_DYNAMIC", "HIGH_RES_TIMERS",
          "RT_MUTEXES", "RT_GROUP_SCHED", "FUTEX", "FUTEX_PI", "NTSYNC")
UNLIMITED = "unlimited"


def optional(fn, *args):
    try:
        return fn(*args)
    except (OSError, ValueError, AttributeError, EOFError, zlib.error):
        return None


def read(path):
    # Fixed kernel interfaces only. Bound decompression and discard partial data.
    compressed = path == "/proc/config.gz"
    size = 2 ** 21 if compressed else 4096
    with (gzip.open if compressed else open)(path, "rb") as stream:
        data = stream.read(size + 1)
    if len(data) <= size:
        return data.decode("ascii", "replace").strip()


def integer(value):
    if value and re.fullmatch(r"-?[0-9]{1,18}", value):
        return int(value)


def kernel(reader):
    def number(path):
        return integer(optional(reader, path))

    config = optional(reader, "/proc/config.gz")
    flags = dict.fromkeys(CONFIG)
    for line in (config or "").splitlines():
        match = re.fullmatch(r"CONFIG_(\w+)=([ymn])|# CONFIG_(\w+) is not set", line)
        if match:
            name = match[1] or match[3]
            if name in flags:
                flags[name] = match[2] or "n"
    rt = number("/sys/kernel/realtime")
    return {
        "realtime": bool(rt) if rt in (0, 1) else None,
        "config": flags,
        "rt_runtime_us": number("/proc/sys/kernel/sched_rt_runtime_us"),
        "rt_period_us": number("/proc/sys/kernel/sched_rt_period_us"),
    }


def cpufreq(reader, affinity):
    # Only sample policies visible to the calling thread. Do not output CPU IDs.
    cpus = sorted(affinity or ())[:256]
    result = {"sampled_cpus": len(cpus)}
    for field in ("scaling_driver", "scaling_governor", "energy_performance_preference",
                  "scaling_available_governors", "scaling_min_freq", "scaling_max_freq",
                  "scaling_cur_freq"):
        values = set()
        count = 0
        for cpu in cpus:
            path = f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/{field}"
            value = optional(reader, path)
            if field.endswith("_freq"):
                khz = integer(value)
                if khz and khz > 0:
                    values.add(khz)
                    count += 1
            elif value and re.fullmatch(r"[\w .-]{1,256}", value, re.ASCII):
                values.update(value.split())
        if field.endswith("_freq"):
            result[field + "_khz"] = {"min": min(values), "max": max(values),
                                      "readings": count} if values else None
        else:
            result[field] = sorted(values) or None
    return result


def capabilities():
    with open("/proc/self/status", "rb") as stream:
        for line in stream:
            if line.startswith(b"CapEff:"):
                return int(line.split(b":", 1)[1], 16)


def limits(name):
    pair = optional(lambda: resource.getrlimit(getattr(resource, "RLIMIT_" + name)))
    return {key: UNLIMITED if value == resource.RLIM_INFINITY else value
            for key, value in zip(("soft", "hard"), pair or (None, None))}


def scheduler(affinity):
    policy = optional(os.sched_getscheduler, 0)
    names = {0: "OTHER", 1: "FIFO", 2: "RR", 3: "BATCH", 5: "IDLE", 6: "DEADLINE", 7: "EXT"}
    reset = getattr(os, "SCHED_RESET_ON_FORK", 0x40000000)
    caps = optional(capabilities)
    low = optional(os.sched_get_priority_min, os.SCHED_FIFO)
    high = optional(os.sched_get_priority_max, os.SCHED_FIFO)

    def target(offset):
        # libs/pbd/pthread_utils.cc, default base -20, no engine/env overrides.
        if low is not None and high is not None:
            return max(low, high + 1 - 20 - offset)

    return {
        "policy": names.get(policy & ~reset, "unknown") if policy is not None else None,
        "reset_on_fork": bool(policy & reset) if policy is not None else None,
        "priority": optional(lambda: os.sched_getparam(0).sched_priority),
        "nice": optional(os.getpriority, os.PRIO_PROCESS, 0),
        "allowed_cpus": len(affinity) if affinity is not None else None,
        "cap_sys_nice": bool(caps & (1 << 23)) if caps is not None else None,
        "cap_ipc_lock": bool(caps & (1 << 14)) if caps is not None else None,
        "rtprio": limits("RTPRIO"), "memlock_bytes": limits("MEMLOCK"),
        "rttime_us": limits("RTTIME"), "fifo_min": low, "fifo_max": high,
        "alsa_default_fifo": {"main": target(0), "proc": target(2)},
    }


def public_file(path, mode):
    """Stat known system files only. Reject symlinks into private locations."""
    pending = path.split("/")[1:]
    current = "/"
    hops = 0
    info = None
    while pending:
        part = pending.pop(0)
        if part in ("", "."):
            continue
        if part == "..":
            current = os.path.dirname(current)
            continue
        if current == "/" and part not in ("usr", "lib", "lib64"):
            return None
        candidate = os.path.join(current, part)
        try:
            info = os.lstat(candidate)
            if stat.S_ISLNK(info.st_mode):
                hops += 1
                if hops > 16:
                    return None
                link = os.readlink(candidate)
                if link.startswith("/"):
                    current = "/"
                pending = link.split("/") + pending
                continue
        except (FileNotFoundError, NotADirectoryError):
            return False
        except OSError:
            return None
        current = candidate
    if info is None or not stat.S_ISREG(info.st_mode):
        return False
    return True if os.access(current, mode) else None


def components(probe):
    bins = ("/usr/bin", "/usr/local/bin")
    libs = ("/usr/lib", "/usr/lib64", "/usr/local/lib", "/usr/local/lib64",
            "/lib", "/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/lib/aarch64-linux-gnu")
    hosts = bins + tuple(d + "/yabridge" for d in libs)

    def visible(dirs, *files, mode=os.R_OK):
        found = False
        for directory in dirs:
            for name in files:
                ok = probe(directory + "/" + name, mode)
                if ok:
                    return True
                if ok is None:
                    found = None
        return found

    result = {
        "wine": visible(bins, "wine", "wine64", mode=os.X_OK),
        "wineserver": visible(bins, "wineserver", mode=os.X_OK),
        "libwine": visible(libs, "libwine.so", "libwine.so.1", "wine/libwine.so.1"),
        "wine_ntdll_unix": visible(libs, "wine/x86_64-unix/ntdll.so", "wine/aarch64-unix/ntdll.so"),
        "proton": visible(bins, "proton", mode=os.X_OK),
        "yabridgectl": visible(bins, "yabridgectl", mode=os.X_OK),
        "yabridge_host": visible(hosts, "yabridge-host.exe", mode=os.X_OK),
        "yabridge_host_so": visible(hosts, "yabridge-host.exe.so"),
    }
    for fmt in ("vst2", "vst3", "clap"):
        result["yabridge_" + fmt] = visible(libs, f"libyabridge-{fmt}.so",
                                           f"yabridge/libyabridge-{fmt}.so")
    return result


def audio(rate, block):
    def period(frames):
        return round(frames * 1_000_000 / rate, 6)

    return {
        "sample_rate_hz": rate, "block_size_frames": block,
        "period_us": period(block), "cycles_per_second": round(rate / block, 6),
        "dummy_listed": rate in RATES and block in BLOCKS,
        "dummy_rates_hz": RATES, "dummy_blocks_frames": BLOCKS,
        "alsa_candidate": rate in RATES and block in ALSA_BLOCKS,
        "alsa_blocks_before_device_filter": ALSA_BLOCKS,
        "device_supported": None,
        "compare_at_requested_rate": [
            {"frames": frames, "period_us": period(frames)}
            for frames in sorted({32, 64, 128, 256, 512, block})
        ],
    }


def warnings(sched, kern, freq, files, request, ram):
    issues = []

    def warn(code, message):
        issues.append({"code": code, "message": message})

    target = sched["alsa_default_fifo"]["main"]
    soft = sched["rtprio"]["soft"]
    if sched["cap_sys_nice"] is not True:
        if soft is None or target is None:
            warn("rtprio_unknown", "Не удалось сравнить лимит RT с приоритетом ALSA.")
        elif soft != UNLIMITED and soft < target:
            warn("rtprio_low", f"Лимит RT ниже FIFO {target} для ALSA по умолчанию. "
                 "Возможен переход к обычному планированию.")
    lock = sched["memlock_bytes"]["soft"]
    if sched["cap_ipc_lock"] is not True:
        if lock is None:
            warn("memlock_unknown", "Не удалось определить лимит блокировки памяти.")
        elif lock != UNLIMITED and (not ram or ram < 0 or lock * 4 < ram * 3):
            warn("memlock_limited", "Лимит блокировки памяти может помешать закрепить рабочие данные.")
    if sched["rttime_us"]["soft"] not in (UNLIMITED, None):
        warn("rttime_limited", "Ограничено процессорное время RT без блокирующего системного вызова.")
    if sched["allowed_cpus"] == 1:
        warn("single_cpu", "Доступен один логический CPU. Параллельная обработка ограничена.")
    runtime, period = kern["rt_runtime_us"], kern["rt_period_us"]
    if runtime == 0:
        warn("rt_zero", "Системный бюджет RT равен нулю.")
    elif runtime == -1 or (period and runtime == period):
        warn("rt_no_reserve", "Бюджет RT не оставляет гарантированного резерва для обычных задач.")
    elif runtime is None or not period:
        warn("rt_budget_unknown", "Системный бюджет RT неизвестен.")
    if kern["realtime"] is None and kern["config"]["PREEMPT_RT"] is None:
        warn("preempt_rt_unknown", "По открытым данным PREEMPT_RT не подтверждён.")
    if not freq["scaling_cur_freq_khz"]:
        warn("frequency_unknown", "Нет снимка частот CPU.")
    elif freq["scaling_cur_freq_khz"]["readings"] != sched["allowed_cpus"]:
        warn("frequency_partial", "Частоты прочитаны только для части разрешённых CPU.")
    if "power" in (freq["energy_performance_preference"] or []):
        warn("energy_preference", "CPU предпочитает экономию энергии. Проверьте задержки под нагрузкой.")
    if not files["wine"] or not files["wineserver"]:
        warn("wine_unconfirmed", "Не удалось подтвердить системную пару wine и wineserver.")
    if not files["yabridge_host"] or not any(files["yabridge_" + f] for f in ("vst2", "vst3", "clap")):
        warn("yabridge_unconfirmed", "Не удалось подтвердить системный хост yabridge и библиотеку моста.")
    elif not files["yabridge_host_so"]:
        warn("host_so_unconfirmed", "Не виден yabridge-host.exe.so. Проверьте комплектность версии моста.")
    if not request["dummy_listed"]:
        warn("dummy_unlisted", "Этой пары нет в списках Dummy.")
    if request["block_size_frames"] * 1000 <= request["sample_rate_hz"]:
        warn("short_cycle", "Цикл не длиннее 1 мс. Проверьте редкие задержки и пропуски сроков.")
    return issues


def collect(rate, block):
    affinity = optional(os.sched_getaffinity, 0)
    sched = scheduler(affinity)
    kern = kernel(read)
    freq = cpufreq(read, affinity)
    files = components(public_file)
    request = audio(rate, block)
    ram = optional(lambda: os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE"))
    return {"schema_version": 1, "scope": "linux_self_and_system", "audio": request,
            "scheduler": sched, "kernel": kern, "cpufreq": freq, "components": files,
            "warnings": warnings(sched, kern, freq, files, request, ram)}


def human(report):
    def show(value):
        if value is None:
            return "?"
        if isinstance(value, bool):
            return "да" if value else "нет"
        if isinstance(value, list):
            return ", ".join(value)
        return str(value)

    a, s, k, f = (report[key] for key in ("audio", "scheduler", "kernel", "cpufreq"))
    print(f"{a['sample_rate_hz']} Гц × {a['block_size_frames']} кадров → "
          f"{a['period_us'] / 1000:.3f} мс на цикл. В списках Dummy — {show(a['dummy_listed'])}, "
          f"кандидат ALSA — {show(a['alsa_candidate'])}.")
    print("Текущий поток проверки —", show(s["policy"]), "prio", show(s["priority"]),
          "nice", show(s["nice"]), "CPU", show(s["allowed_cpus"]))
    print("Лимиты soft/hard", *(key + "=" + "/".join(map(show, s[key].values()))
                                for key in ("rtprio", "memlock_bytes", "rttime_us")))
    print("Ориентир FIFO для ALSA Main/Proc —", show(s["alsa_default_fifo"]["main"]),
          "/", show(s["alsa_default_fifo"]["proc"]))
    print("Ядро — realtime", show(k["realtime"]), "PREEMPT_RT", show(k["config"]["PREEMPT_RT"]),
          "бюджет RT", show(k["rt_runtime_us"]), "/", show(k["rt_period_us"]), "мкс")
    cur = f["scaling_cur_freq_khz"]
    print("CPU —", show(f["scaling_driver"]), show(f["scaling_governor"]),
          f"{cur['min']}–{cur['max']} кГц" if cur else "?")
    print("Системные файлы —", " ".join(key + "=" + show(value)
                                       for key, value in report["components"].items()))
    for issue in report["warnings"]:
        print(f"  [{issue['code']}] {issue['message']}")
    print("? — нет данных. Устройства, запуск плагинов и фактическая задержка не проверялись.")


def positive(value):
    count = int(value)
    if not 1 <= count <= 2**31 - 1:
        raise argparse.ArgumentTypeError("ожидается целое число от 1 до 2147483647")
    return count


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sample-rate", type=positive, default=48000, help="частота в Гц (48000)")
    parser.add_argument("--block-size", type=positive, default=128, help="кадров в блоке (128)")
    parser.add_argument("--json", action="store_true", help="структурированный отчёт")
    args = parser.parse_args()
    report = collect(args.sample_rate, args.block_size)
    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        human(report)


if __name__ == "__main__":
    main()
