import csv
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from gso_calibration import compare_rows, matched, plan_rates, postflight, preflight, read_plan


def probe(size, rate):
    offered = min(rate, 150_000 if size == 64 else 200_000)
    return [size, rate, rate * 2, offered * 2, offered * 2, offered * 2,
            0, (rate - offered) * 2, 2_000_000_000, 1_000_000_000, 1_000_000_000, 0]


class CalibrationTests(unittest.TestCase):
    def test_plan_and_complete_ledger(self):
        with TemporaryDirectory() as directory:
            controls = Path(directory) / "direct.csv"
            plan = Path(directory) / "rates.csv"
            rates = preflight(controls, plan, (64, 1400), probe, 100)
            self.assertEqual(rates, {64: (90_000, 120_000, 142_000),
                                     1400: (120_000, 160_000, 190_000)})
            postflight(controls, rates, probe)
            keys, healthy, drift, hz = read_plan(controls, plan, (64, 1400))
            self.assertEqual(len(keys), 6)
            self.assertTrue(all(healthy.values()))
            self.assertEqual(drift, {"64": 0.0, "1400": 0.0})
            self.assertEqual(hz, 100)
            with controls.open() as stream:
                self.assertEqual(len(list(csv.DictReader(stream))), 20)
            with controls.open("a") as stream:
                stream.write(controls.read_text().splitlines()[-1] + "\n")
            with self.assertRaises(AssertionError):
                read_plan(controls, plan, (64, 1400))

    def test_invalid_load_and_matching(self):
        with self.assertRaises(ValueError):
            plan_rates(5000)
        self.assertTrue(matched(100_000, 99_000, 100_000, True))
        self.assertFalse(matched(100_000, 97_000, 100_000, True))
        self.assertFalse(matched(80_000, 80_000, 100_000, True))
        self.assertFalse(matched(100_000, 100_000, 100_000, False))

    def test_compare_keeps_unmatched_and_uses_actual_tick_rate(self):
        rows = []
        for sample, offered_on in (("0", 99_000), ("1", 90_000)):
            for backend, accepted in (("plain_8", 100_000), ("gso_8", offered_on)):
                rows.append(dict(sample=sample, backend=backend, direction="outbound",
                                 bytes="64", target_pps="100000", accepted=str(accepted),
                                 received=str(accepted), sender_elapsed_ns="1000000000",
                                 owner_ticks="50"))
        with TemporaryDirectory() as directory:
            path = Path(directory) / "matches.csv"
            count, pairs = compare_rows(rows, {("64", "100000"): True},
                                        {"64": 0.0}, 200, path)
            self.assertEqual((count, pairs), (1, 2))
            with path.open() as stream:
                matches = list(csv.DictReader(stream))
            self.assertEqual([r["matched"] for r in matches], ["1", "0"])
            self.assertEqual(float(matches[0]["cpu_off_ns"]), 2500.0)


if __name__ == "__main__":
    unittest.main()
