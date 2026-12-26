# SPDX-License-Identifier: GPL-3.0-or-later
"""Lightweight checks for the derived probe and its archived observations."""
import csv
from contextlib import redirect_stdout
import io
import unittest

if __package__:
    from . import region_phases as probe
else:
    import region_phases as probe


def load(name):
    with (probe.HERE / name).open(newline="") as fp:
        return [{k: int(v) for k, v in row.items()} for row in csv.DictReader(fp)]


class RegionTimings(unittest.TestCase):
    def test_build_inputs(self):
        for cached in (False, True):
            code = probe.instrument(cached)
            self.assertEqual(code.count("strcmp(i->second->property_name()"), 5)
            self.assertEqual(code.count("key == Properties::"), 5)
            self.assertEqual(code.count("FadeEventCache::current ()"), int(cached))
            self.assertIn("reference != xml (*clip, true)", code)
            self.assertIn("sums.events += elapsed (started)", code)
            self.assertLess(code.index("playlist ()->freeze"), code.index("clip->set_fade_in"))
            self.assertLess(code.index("clip->set_scale_amplitude"), code.index("playlist ()->thaw"))

    def test_paired_runs(self):
        for archive in ("region_properties.csv", "region_fades.csv"):
            rows = load(archive)
            self.assertEqual(len(rows), 18)
            for row in rows:
                self.assertEqual((row["regions"], row["curves"]), (10000, 50000))
            with redirect_stdout(io.StringIO()) as out:
                probe.report(rows)
            self.assertEqual(out.getvalue().count("8 runs"), 2)
            for name, value in (("properties_ns", rows[0]["basic_ns"] + 1),
                                ("total_ns", 1), ("events_ns", rows[0]["total_ns"]),
                                ("curves", 0), ("by_id", 1), ("trial", 0)):
                with self.subTest(field=name), self.assertRaises(ValueError):
                    probe.report([dict(rows[0], **{name: value})] + rows[1:])
            with self.assertRaises(ValueError):
                probe.report(rows[:-1])


if __name__ == "__main__":
    unittest.main()
