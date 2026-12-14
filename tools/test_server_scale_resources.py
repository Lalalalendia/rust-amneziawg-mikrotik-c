"""Controls for measured-result admission; no fixture executable required."""
import unittest

from server_scale_resources import process_usage, sample_counts


class MeasurementTests(unittest.TestCase):
    def test_exact_verified_datagram_counts(self):
        row = sample_counts(
            "AWG_SCALE_SAMPLE_V1 peers=256 rounds=128 datagrams=65536 elapsed_ns=2000000000",
            256,
        )
        self.assertEqual(row["paced_verified_pps"], 32768)
        self.assertEqual(row["verified_datagrams"], 65536)

    def test_reject_incomplete_duplicate_or_zero_interval(self):
        valid = "AWG_SCALE_SAMPLE_V1 peers=16 rounds=128 datagrams=4096 elapsed_ns=1"
        for bad in (
            "",
            valid + "\n" + valid,
            valid.replace("4096", "4095"),
            valid.replace("elapsed_ns=1", "elapsed_ns=0"),
            valid.replace("peers=16", "peers=64"),
            valid + " extra",
        ):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                sample_counts(bad, 16)

    def test_process_measurements_remain_separate_from_round_interval(self):
        row = process_usage("2.12\t0.90\t0.20\t16384\n")
        self.assertEqual(row["process_peak_rss_kib"], 16384)
        self.assertEqual(row["process_system_seconds"], 0.20)
        self.assertEqual(process_usage("0.00\t0.00\t0.00\t1")["process_wall_seconds"], 0.0)

    def test_reject_nonfinite_and_invalid_process_values(self):
        for bad in ("", "nan\t0\t0\t1", "1\t-1\t0\t1", "1\t0\t0\t0"):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                process_usage(bad)


if __name__ == "__main__":
    unittest.main()
