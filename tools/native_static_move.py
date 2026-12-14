#!/usr/bin/env python3
"""Compare C immediate port following with Rust fresh-handshake recovery."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

from native_endpoint_probe import INNER, Lab, command
from native_static_pair import FRONT, common_front, handshake_times, owner
from original_native_server import MOVED_PORT, REFERENCE, parallel_ping, phase


def move(lab):
    lab.ns(1, "wg", "set", "wg-proof", "listen-port", str(MOVED_PORT))
    if int(lab.ns(1, "wg", "show", "wg-proof", "listen-port", capture=True)) != MOVED_PORT:
        raise ValueError("port change did not take effect")


def prove_old_route_rejects_move(lab, initial):
    # Under the old key/index the adapter must refuse a new source.
    # An expected ping timeout is distinct from a missing tool or runner failure.
    result = subprocess.run(
        ["ip", "netns", "exec", lab.names[1], "ping", "-n", "-q",
         "-c", "2", "-i", "0.2", "-W", "2", "-w", "4", INNER[0]],
        capture_output=True, text=True, timeout=8,
    )
    if result.returncode != 1 or "0 received" not in result.stdout:
        raise ValueError("new port unexpectedly forwarded old session or fixture failed")
    replies = parallel_ping(lab, [(2, INNER[0]), (0, INNER[2])])
    after = lab.observe()
    for field in ("rx_bytes", "tx_bytes"):
        if after["b"][field] <= initial["b"][field]:
            raise ValueError("unmoved peer stopped working")
        if after["a"][field] != initial["a"][field]:
            raise ValueError("unexpected native traffic for moved peer")
    return {"moved_peer_replies": 0, "unmoved_peer_replies": sum(replies),
            "peers": after}


def rehandshake(lab):
    # Only the lab client's peer state is reset. Interface keys, server peer
    # configuration and the adapter are unchanged.
    lab.ns(1, "wg", "set", "wg-proof", "peer", lab.public[0], "remove")
    lab.ns(1, "wg", "set", "wg-proof", "peer", lab.public[0],
           "allowed-ips", INNER[0] + "/32", "endpoint", FRONT)


def run(binary, recovery):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-move-") as directory:
            lab.configure(Path(directory))
        common_front(lab)
        paths = [(1, INNER[0]), (2, INNER[0]), (0, INNER[1]), (0, INNER[2])]
        initial = lab.observe()
        with owner(lab, binary, leased=recovery, rehandshake=recovery):
            admitted = phase(lab, initial, paths[:2])
            before = phase(lab, admitted["peers"], paths)
            initial_times = handshake_times(lab)
            time.sleep(1.1)
            move(lab)
            blocked = None
            previous = before["peers"]
            if recovery:
                blocked = prove_old_route_rejects_move(lab, previous)
                if handshake_times(lab) != initial_times:
                    raise ValueError("unexpected handshake during negative control")
                previous = blocked["peers"]
                rehandshake(lab)
                # The moved peer must initiate its new key before server pings.
                initiated = phase(lab, previous, paths[:2])
                previous = initiated["peers"]
            after = phase(lab, previous, paths)
            final_times = handshake_times(lab)
            if final_times[1] != initial_times[1]:
                raise ValueError("unmoved peer unexpectedly rekeyed")
            if recovery and final_times[0] <= initial_times[0]:
                raise ValueError("new native handshake was not observed")
            if not recovery and final_times[0] != initial_times[0]:
                raise ValueError("C did not demonstrate immediate port following")
            if len({item["native_shared_endpoint"] for item in (admitted, before, after)}) != 1:
                raise ValueError("shared backend changed")
        return {
            "initial": admitted,
            "before_move": before,
            "old_session_control": blocked,
            "after_move": after,
            "initial_handshakes": initial_times,
            "final_handshakes": final_times,
            "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        }
    finally:
        lab.cleanup()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--reference-tree", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    revision = command("git", "-C", str(args.reference_tree), "rev-parse", "HEAD",
                       capture=True).decode().strip()
    if revision != REFERENCE:
        raise ValueError("unexpected reference checkout")
    report = {
        "schema": "awg-native-port-recovery-pair-v1",
        "reference_revision": revision,
        "revision": command("git", "rev-parse", "HEAD", capture=True).decode().strip(),
        "kernel": command("uname", "-r", capture=True).decode().strip(),
        "c": run(args.reference.resolve(strict=True), False),
        "rust": run(args.rust.resolve(strict=True), True),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
