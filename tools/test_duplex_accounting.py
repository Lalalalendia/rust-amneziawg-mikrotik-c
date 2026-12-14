"""Accounting negative controls for duplex measurements."""
from contextlib import closing
import unittest

from duplex_accounting import accepted_buckets, idle, overlap, summarize
from packet_flow_duplex import assert_empty
from paired_udp import peer


class DuplexAccountingTests(unittest.TestCase):
    def test_loss_and_generator_shortfall_are_separate(self):
        sent = bytes([1, 0, 1, 0])
        seen = bytes([1, 0, 0, 0])
        row = summarize(4, 1, (3, 1000, 50), sent, (1, 20), seen)
        self.assertEqual(row["skipped_slots"], 1)
        self.assertEqual(row["sender_rejected"], 1)
        self.assertEqual(row["loss"], 1)
        self.assertEqual(row["received_in_window"], 0)

    def test_reject_cross_direction_or_unoffered_sequence(self):
        for seen in (bytes([0, 1]), bytes([1, 2]), b""):
            with self.subTest(seen=seen), self.assertRaises(ValueError):
                summarize(2, 1, (1, 100, 1), bytes([1, 0]), (0, 1), seen)

    def test_reject_impossible_counts(self):
        for tx, rx in (((0, 1, 1), (0, 1)), ((3, 1, 1), (0, 1)),
                       ((2, 0, 1), (0, 1)), ((2, 1, 1), (2, 1))):
            with self.subTest(tx=tx, rx=rx), self.assertRaises(ValueError):
                summarize(2, 1, tx, bytes([1, 0]), rx, bytes([1, 0]))

    def test_overlap_distinguishes_sequential_and_concurrent_slots(self):
        a = {"accepted_slot_buckets": accepted_buckets(bytes([1, 1] + [0] * 8), 10)}
        b = {"accepted_slot_buckets": accepted_buckets(bytes([0] * 8 + [1, 1]), 10)}
        self.assertEqual(overlap(a, b), 0)
        self.assertEqual(overlap(a, a), 2)
        self.assertEqual(overlap(a, idle(1)), 0)


    def test_idle_socket_check_preserves_timeout_and_rejects_residue(self):
        with closing(peer()) as sender, closing(peer()) as receiver:
            original = receiver.gettimeout()
            assert_empty(receiver)
            self.assertEqual(receiver.gettimeout(), original)
            sender.sendto(b"unexpected", receiver.getsockname())
            with self.assertRaises(ValueError):
                assert_empty(receiver)
            self.assertEqual(receiver.gettimeout(), original)
            assert_empty(receiver)


if __name__ == "__main__":
    unittest.main()
