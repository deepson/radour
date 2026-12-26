# SPDX-License-Identifier: GPL-3.0-or-later
"""M1 / BACK-02. Create or inspect a 48 kHz loopback fixture. Never opens a device."""
import argparse
from pathlib import Path
import shlex
import tempfile
import wave
import xml.etree.ElementTree as ET

import numpy as np
from scipy.io import wavfile
from scipy.signal import correlate

RATE = 48000
FRAMES = 96037
TICKS = 5880


def probe():
    # Deterministic independent samples, identical left/right, peak -36 dBFS.
    return np.random.default_rng(9073).integers(-512, 512, size=FRAMES, dtype=np.int16)


def prepare(example, dest):
    """Use only the bundled example's XML, not an arbitrary user's recordings or peak files."""
    xml = (example / "Base.ardour").read_bytes()
    session = ET.fromstring(xml)
    sources = session.findall("Sources/Source")
    if (session.get("name") != "Base" or session.get("sample-rate") != str(RATE)
            or len(sources) != 2 or any(s.get("name") != "Signal.wav" for s in sources)
            or len(session.findall("Playlists/Playlist/Region")) != 1):
        raise ValueError("Нужен комплектный пример Base")
    dest.mkdir(mode=0o700)
    path = dest / "Base.ardour"
    path.write_bytes(xml)
    media = dest / "interchange/Base/audiofiles"
    media.mkdir(parents=True)
    with wave.open(str(media / "Signal.wav"), "wb") as stream:
        stream.setparams((2, 2, RATE, FRAMES, "NONE", "not compressed"))
        stream.writeframes(np.repeat(probe(), 2).astype("<i2").tobytes())
    return path


def estimate(reference, recording, start):
    """Find three independent positions; an ambiguous signal is never a calibration."""
    size = 4096
    end = min(len(recording), len(reference) - start) - 2048
    if end < 2048 + 3 * size:
        raise ValueError("Слишком короткий дубль. Запишите две секунды от начала")
    if not np.all(np.isfinite(recording)) or np.max(np.abs(recording)) >= .999:
        raise ValueError("Перегрузка или повреждение записи")
    offsets, scores = [], []
    for pos in np.linspace(2048, end-size, 3, dtype=int):
        part = recording[pos:pos+size].astype(np.float64)
        part -= part.mean()
        dots = correlate(reference, part, mode="valid", method="fft")
        best = int(np.argmax(np.abs(dots)))
        snippet = reference[best:best+size]
        denom = np.linalg.norm(part) * np.linalg.norm(snippet-snippet.mean())
        score = float(dots[best] / denom) if denom else 0.
        dots[max(0, best-4):best+5] = 0
        if abs(score) < .45 or np.max(np.abs(dots)) >= .75 * abs(score) * denom:
            raise ValueError("Нет уверенного возврата тестового сигнала. Проверьте вход и выход")
        scores.append(score)
        offsets.append(int(start + pos - best))
    if max(offsets)-min(offsets) > 1 or min(scores)*max(scores) <= 0:
        raise ValueError(f"Неустойчивая петля, измерения {offsets}. Проверьте XRUN и частоту")
    return offsets, scores


def analyze(path):
    session = ET.parse(path)
    media = path.parent / "interchange/Base/audiofiles"
    rate, ref = wavfile.read(media / "Signal.wav")
    if (rate != RATE or ref.shape != (FRAMES, 2) or not np.array_equal(ref[:, 0], probe())
            or not np.array_equal(ref[:, 0], ref[:, 1])):
        raise ValueError("Этот файл не содержит тестовый сигнал loopback.py")
    sources = {s.get("id"): s.get("name") for s in session.findall("Sources/Source")}
    takes = [r for r in session.findall("Playlists/Playlist/Region")
             if sources.get(r.get("source-0")) != "Signal.wav"]
    if len(takes) != 1:
        raise ValueError("Для измерения нужен ровно один новый дубль")
    region = takes[0]
    name = sources[region.get("source-0")]
    if not name or Path(name).name != name or not name.endswith(".wav"):
        raise ValueError("Ожидался внутренний WAV")
    rate, raw = wavfile.read(media / name, mmap=True)
    if rate != RATE or raw.ndim != 1 or raw.dtype != np.float32:
        raise ValueError("Ожидался моно WAV Float32, 48 кГц")

    def frame(field):
        if not field.startswith("a") or not field[1:].isdigit():
            raise ValueError("Ожидалась аудиошкала")
        return int(field[1:]) // TICKS

    length, start = map(frame, region.get("length").split("@"))
    trim = frame(region.get("start"))
    if trim + length > len(raw):
        raise ValueError("Обрыв WAV")
    offsets, scores = estimate(ref[:, 0].astype(np.float64), raw[trim:trim+min(length, FRAMES)], start)
    residual = sorted(offsets)[1]
    correction = trim + residual
    return offsets, scores, residual, correction


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    root = Path(__file__).resolve().parents[3]
    kit = root / "local/GPUI"
    if not kit.exists():
        kit = root.parent / "GPUI"
    commands = parser.add_subparsers(dest="op", required=True)
    create = commands.add_parser("prepare")
    create.add_argument("--out", type=Path, default=kit/"exports")
    check = commands.add_parser("measure")
    check.add_argument("session", type=Path)
    args = parser.parse_args()
    if args.op == "prepare":
        args.out.mkdir(mode=0o700, parents=True, exist_ok=True)
        folder = Path(tempfile.mkdtemp(prefix="calibration-", dir=args.out))
        path = prepare(kit/"examples/Base", folder/"Base")
        print(shlex.join([str(root/"run.sh"), "--gpui", "--ardour", str(path.resolve()), "--live"]))
    else:
        offsets, scores, residual, correction = analyze(args.session)
        print(f"Остаток {offsets} отсч.  ·  {residual*1000/RATE:+.3f} мс  ·  корреляция {min(map(abs,scores)):.3f}")
        if scores[0] < 0:
            print("Полярность возврата инвертирована")
        if 0 <= correction <= RATE // 2:
            print(f"Для повторного измерения от исходного примера добавьте --latency-frames {correction}")
        else:
            raise ValueError("Поправка за пределами --live. Проверьте задержки, указанные в JACK")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, ET.ParseError) as err:
        raise SystemExit(f"Измерение не выполнено. {err}") from err
