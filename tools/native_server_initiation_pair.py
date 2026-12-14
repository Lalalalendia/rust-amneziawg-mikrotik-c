#!/usr/bin/env python3
"""Real server-first handshake after a controlled native server peer reset."""
import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import time

from native_endpoint_probe import INNER, Lab, command
from native_static_pair import common_front, handshake_times, owner
from original_native_server import REFERENCE, phase, shared_endpoint

UP = [(1, INNER[0]), (2, INNER[0])]
DOWN = [(0, INNER[1]), (0, INNER[2])]


def reset_native_peers(lab, backend):
    # Reset only native server peer state, not the proxy or clients.
    # Retain interface keys, listen port, inner routes and shared endpoint.
    for index, key in enumerate(lab.public[1:]):
        lab.ns(0, "wg", "set", "wg-proof", "peer", key, "remove")
        lab.ns(0, "wg", "set", "wg-proof", "peer", key,
               "allowed-ips", INNER[index + 1] + "/32", "endpoint", backend)
    if handshake_times(lab) != [0, 0]:
        raise ValueError("native server peer state was not reset")
    before = lab.observe()
    if shared_endpoint(before) != backend:
        raise ValueError("native server endpoint changed during reset")
    return before


def run(binary, rust):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-server-init-") as directory:
            lab.configure(Path(directory))
        common_front(lab)
        initial = lab.observe()
        with owner(lab, binary, leased=rust, server_init=rust):
            admitted = phase(lab, initial, UP)
            original_times = handshake_times(lab)
            backend = admitted["native_shared_endpoint"]
            time.sleep(1.1)
            before = reset_native_peers(lab, backend)
            # Only the server originates inner traffic after reset. Neither
            # client is reconfigured or sends an initiating ping.
            server_first = phase(lab, before, DOWN)
            new_times = handshake_times(lab)
            if not all(new > old for old, new in zip(original_times, new_times)):
                raise ValueError("server-first kernel handshake not confirmed")
            simultaneous = phase(lab, server_first["peers"], UP + DOWN)
            if any(row["native_shared_endpoint"] != backend
                   for row in (admitted, server_first, simultaneous)):
                raise ValueError("shared backend changed")
            if sum(row["verified_ping_replies"]
                   for row in (admitted, server_first, simultaneous)) != 32:
                raise ValueError("incomplete server-first exchange")
        return {
            "initial_client_first": admitted,
            "server_first_after_reset": server_first,
            "simultaneous_after_server_first": simultaneous,
            "initial_handshakes": original_times,
            "new_handshakes": new_times,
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
        "schema": "awg-native-server-first-pair-v1",
        "reference_revision": revision,
        "revision": command("git", "rev-parse", "HEAD", capture=True).decode().strip(),
        "kernel": command("uname", "-r", capture=True).decode().strip(),
        "profile": "identity-headers-zero-padding",
        "c": run(args.reference.resolve(strict=True), False),
        "rust": run(args.rust.resolve(strict=True), True),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
