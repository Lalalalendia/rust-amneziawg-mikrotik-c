#!/usr/bin/env python3
"""Compare natural server-initiated rekey with kernel direction counters."""
import argparse
import hashlib
import json
from pathlib import Path
import tempfile
import time

from native_endpoint_probe import Lab, command
from native_endpoint_relay import NATIVE
from native_server_initiation_pair import UP, DOWN, reset_native_peers
from native_static_pair import common_front, handshake_times, owner
from original_native_server import REFERENCE, phase

DURATION = 195.0
TABLE = "awg_rekey_proof"
COUNTERS = ("server_init", "client_init", "server_response", "client_response")


def install_counters(lab, backend):
    # Only loopback traffic between the two native sockets in this newly
    # created namespace. Count message types, not payloads or peer keys.
    port = int(backend.rsplit(":", 1)[1])
    if not 0 < port <= 65535 or port == NATIVE[1]:
        raise ValueError("invalid backend port")
    rules = [
        f"add table ip {TABLE}",
        f"add chain ip {TABLE} observe {{ type filter hook output priority 0; policy accept; }}",
    ]
    for name in COUNTERS:
        rules.append(f"add counter ip {TABLE} {name}")
        source, target = ((NATIVE[1], port) if name.startswith("server_")
                          else (port, NATIVE[1]))
        word = "0x01000000" if name.endswith("_init") else "0x02000000"
        rules.append(
            f'add rule ip {TABLE} observe oifname "lo" ip saddr 127.0.0.1 '
            f"ip daddr 127.0.0.1 udp sport {source} udp dport {target} "
            f"@th,64,32 {word} counter name {name}"
        )
    lab.ns(0, "nft", "-f", "-", input_bytes=("\n".join(rules) + "\n").encode())
    if read_counters(lab) != dict.fromkeys(COUNTERS, 0):
        raise ValueError("unexpected initial counter values")


def read_counters(lab):
    report = json.loads(lab.ns(0, "nft", "-j", "list", "table", "ip", TABLE,
                               capture=True))
    values = {}
    for item in report["nftables"]:
        entry = item.get("counter", {})
        if entry.get("name") in COUNTERS:
            values[entry["name"]] = int(entry["packets"])
    if set(values) != set(COUNTERS):
        raise ValueError("incomplete direction counter evidence")
    return values


def delta(before, after):
    values = {name: after[name] - before[name] for name in COUNTERS}
    if min(values.values()) < 0:
        raise ValueError("counter reset or wrap")
    return values


def verify_server_direction(counts):
    if (counts["server_init"] < 2 or counts["client_response"] < 2
            or counts["client_init"] != 0 or counts["server_response"] != 0):
        raise ValueError(f"server-first direction not established: {counts}")


def measured_round(lab, previous, baseline, backend, started, paths):
    row = phase(lab, previous["peers"], paths)
    if row["native_shared_endpoint"] != backend:
        raise ValueError("native endpoint changed")
    row["elapsed_seconds"] = time.monotonic() - started
    row["handshake_times"] = handshake_times(lab)
    row["direction_counts"] = delta(baseline, read_counters(lab))
    return row


def natural_rekey(lab, previous, backend, initial_times, baseline):
    started = time.monotonic()
    rows = []
    # The server is the sole initiator of inner traffic; clients reply.
    # No peer reset, timer tuning, key changes, or injected handshakes
    # anywhere in this measured interval.
    while time.monotonic() - started < DURATION:
        current = measured_round(lab, previous, baseline, backend, started, DOWN)
        rows.append(current)
        previous = current
        time.sleep(5)
    final = measured_round(lab, previous, baseline, backend, started, UP + DOWN)
    rows.append(final)
    if not all(new > old for old, new in zip(initial_times, final["handshake_times"])):
        raise ValueError("both native peers must complete a fresh handshake")
    verify_server_direction(final["direction_counts"])
    first = next((row for row in rows
                  if all(new > old for old, new in zip(initial_times, row["handshake_times"]))),
                 None)
    if first is None or sum(row["verified_ping_replies"] for row in rows) != 8 * (len(rows) - 1) + 16:
        raise ValueError("incomplete natural server rekey evidence")
    return {
        "initial_handshakes": initial_times,
        "rounds": rows,
        "first_both_rekeyed_seconds_upper_bound": first["elapsed_seconds"],
        "elapsed_seconds": final["elapsed_seconds"],
        "direction_counts": final["direction_counts"],
        "verified_ping_replies": sum(row["verified_ping_replies"] for row in rows),
    }


def run(binary, rust):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-server-rekey-") as directory:
            lab.configure(Path(directory))
        common_front(lab)
        initial = lab.observe()
        with owner(lab, binary, leased=rust, rekey=rust, server_init=rust):
            admitted = phase(lab, initial, UP)
            original_times = handshake_times(lab)
            backend = admitted["native_shared_endpoint"]
            install_counters(lab, backend)
            time.sleep(1.1)
            # Controlled setup only: make the server the initial handshake
            # initiator, without changing client keys or proxy routes.
            before = reset_native_peers(lab, backend)
            server_first = phase(lab, before, DOWN)
            initial_times = handshake_times(lab)
            if not all(new > old for old, new in zip(original_times, initial_times)):
                raise ValueError("controlled server-first setup did not complete")
            baseline = read_counters(lab)
            verify_server_direction(baseline)
            if server_first["native_shared_endpoint"] != backend:
                raise ValueError("shared backend changed in setup")
            renewal = natural_rekey(lab, server_first, backend, initial_times, baseline)
        return {
            "initial_client_first": admitted,
            "server_first_setup": server_first,
            "setup_direction_counts": baseline,
            "natural_server_rekey": renewal,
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
        "schema": "awg-native-natural-server-rekey-pair-v1",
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
