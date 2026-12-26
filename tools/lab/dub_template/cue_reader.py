# SPDX-License-Identifier: GPL-3.0-or-later
"""Isolated adapter for the packaged C ABI in gtk2_ardour/dub_cues.h."""
from contextlib import contextmanager
import ctypes as c
import json
import os
import sys


class Bytes(c.Structure):
    _fields_ = [("data", c.c_void_p), ("size", c.c_size_t)]

    @classmethod
    def borrow(cls, value):
        return cls(c.cast(c.c_char_p(value), c.c_void_p), len(value))

    def text(self):
        return c.string_at(self.data, self.size).decode("utf-8") if self.size else ""


class Row(c.Structure):
    _fields_ = [("start", c.c_int64), ("end", c.c_int64), ("actor", Bytes), ("text", Bytes)]


class Result(c.Structure):
    _fields_ = [("ok", c.c_int), ("message", Bytes), ("count", c.c_size_t),
                ("cues", c.POINTER(Row)), ("indices", c.POINTER(c.c_size_t))]


def read(library, raw, patterns):
    # The host provides some VST symbols only at launch. These three Rust calls
    # are independent of VST and do not require a running engine.
    lib = c.CDLL(library, mode=os.RTLD_LAZY)
    lib.daw_cues_parse.argtypes = [Bytes]
    lib.daw_cues_filter.argtypes = [Bytes, c.POINTER(Bytes), c.c_size_t]
    lib.daw_cues_parse.restype = lib.daw_cues_filter.restype = c.POINTER(Result)
    lib.daw_cues_free.argtypes = [c.POINTER(Result)]
    lib.daw_cues_free.restype = None

    @contextmanager
    def checked(ptr):
        if not ptr:
            raise ValueError("DAW Lab не вернула результат импорта")
        try:
            view = ptr.contents
            if not view.ok or view.message.size:
                # A partial import would lose cues in a new project.
                raise ValueError(view.message.text() or "Ошибка импорта")
            yield view
        finally:
            lib.daw_cues_free(ptr)

    with checked(lib.daw_cues_parse(Bytes.borrow(raw))) as parsed:
        actors = (Bytes * parsed.count)()
        for i in range(parsed.count):
            actors[i] = parsed.cues[i].actor
        counts, indices = [], []
        assigned = set()
        for pattern in patterns:
            encoded = pattern.encode("utf-8")
            with checked(lib.daw_cues_filter(Bytes.borrow(encoded), actors, parsed.count)) as hits:
                if not hits.count:
                    raise ValueError(f"Нет реплик для роли {len(counts) + 1}. Проверьте --roles и имена в ASS/SRT.")
                ids = hits.indices[:hits.count]
                if not assigned.isdisjoint(ids):
                    raise ValueError("Две роли не могут совпадать")
                assigned.update(ids)
                counts.append(hits.count)
                indices.append(ids[:4])

        # Only the dialogue excerpt can be shortened. The wizard reuses each
        # actor as a literal filter key (four rows, at most 4096 bytes per actor).
        head = []
        for i in range(min(parsed.count, 4)):
            row = parsed.cues[i]
            head.append([row.start, row.end, row.actor.text(), row.text.text()[:160]])
        return {"total": parsed.count, "counts": counts, "indices": indices, "head": head}


if __name__ == "__main__":
    try:
        filters = json.loads(sys.stdin.buffer.readline())
        print(json.dumps(read(sys.argv[1], sys.stdin.buffer.read(), filters)))
    except ValueError as e:
        sys.exit(str(e))
