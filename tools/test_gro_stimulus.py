"""Regression checks for the direction and source mode of the protected sweep."""
from pathlib import Path
import unittest
from unittest.mock import patch

import protected_udp_open_loop as sweep


class StimulusTests(unittest.TestCase):
    @patch.object(sweep, "collect")
    @patch.object(sweep, "prime")
    @patch.object(sweep, "startup", return_value=("127.0.0.1", 9000))
    @patch.object(sweep.subprocess, "Popen")
    def test_both_directions_keep_selected_source(self, popen, startup, prime, collect):
        for direction, words in (("outbound", (4, 400)), ("inbound", (400, 4))):
            for grouped in (False, True):
                with self.subTest(direction=direction, grouped=grouped):
                    sweep.measure("range_hp", "c_plain", Path("owner"), Path("helper"),
                                  (0, 1, 2), direction, 64, 1000, source_gso=grouped)
                    client, server, front, remote = prime.call_args.args[:4]
                    flow = (client, server, front, remote)
                    if direction == "inbound":
                        flow = (server, client, remote, front)
                    collect.assert_called_once_with(
                        popen.return_value, *flow, words, sweep.payload(64),
                        1000, 2, Path("helper"), source_gso=grouped)
                    collect.reset_mock()

    @patch.object(sweep, "run_native")
    def test_direct_control_keeps_selected_source(self, run):
        bits = bytes([1] * 8)
        run.return_value = (bits, 8, 1, 1, bits, 0, 1)
        for grouped in (False, True):
            with self.subTest(grouped=grouped):
                sweep.direct(Path("helper"), (0, 1, 2), 64, 8, 1, source_gso=grouped)
                self.assertIs(run.call_args.kwargs["source_gso"], grouped)


if __name__ == "__main__":
    unittest.main()
