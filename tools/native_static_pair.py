#!/usr/bin/env python3
"""Matched static C/Rust native server acceptance; no mobility or load claim."""
import argparse
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

from native_endpoint_probe import INNER, Lab, command
from native_endpoint_relay import FRONTS
from original_native_server import REFERENCE, config, phase

FRONT = f"{FRONTS[0][0]}:{FRONTS[0][1]}"


@contextmanager
def owner(lab, binary, leased=False, rekey=False, rehandshake=False, ip_move=False,
          server_init=False):
    values = config(lab)
    values["AWG_LISTEN"] = FRONT
    if leased:
        values["AWG_TEST_STATIC_LEASE"] = "1"
    if leased and rekey:
        values["AWG_TEST_STATIC_REKEY"] = "1"
    if leased and rehandshake:
        values["AWG_TEST_REHANDSHAKE_LEASE"] = "1"
    if leased and rehandshake and ip_move:
        values["AWG_TEST_IP_MOVE"] = "1"
    if leased and server_init:
        values["AWG_TEST_SERVER_INIT"] = "1"
    process = subprocess.Popen(
        ["ip", "netns", "exec", lab.names[0], str(binary)],
        env=values, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        until = time.monotonic() + 5
        while time.monotonic() < until:
            if process.poll() is not None:
                raise RuntimeError(f"fixture startup exited: {process.returncode}")
            sockets = lab.ns(0, "ss", "-H", "-lun", capture=True).decode()
            if any(FRONT in row.split() for row in sockets.splitlines()):
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("fixture listener startup")
        yield process
        if process.poll() is not None:
            raise RuntimeError("fixture exited before acceptance finished")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=3)
                raise


def common_front(lab):
    # Both clients address the same specific front. B reaches it through
    # its existing veth gateway; no host forwarding or public routing.
    lab.ip(2, "route", "add", FRONTS[0][0] + "/32", "via", FRONTS[1][0])
    lab.ns(2, "wg", "set", "wg-proof", "peer", lab.public[0], "endpoint", FRONT)


def handshake_times(lab):
    return [int(row[0]) for row in lab.peer_field("latest-handshakes")]


def rekey_phases(lab, previous, paths, started):
    # No key resets, endpoint changes, or synthetic handshake injection.
    initial = handshake_times(lab)
    if min(initial) <= 0:
        raise ValueError("missing initial kernel handshake")
    rounds = []
    while time.monotonic() - started < 195:
        current = phase(lab, previous["peers"], paths)
        current["elapsed_seconds"] = time.monotonic() - started
        current["handshake_times"] = handshake_times(lab)
        rounds.append(current)
        previous = current
        time.sleep(5)
    final = phase(lab, previous["peers"], paths)
    final["elapsed_seconds"] = time.monotonic() - started
    final["handshake_times"] = handshake_times(lab)
    rounds.append(final)
    if not all(new > old for old, new in zip(initial, final["handshake_times"])):
        raise ValueError("kernel did not confirm natural rekey for both peers")
    return {"initial_handshake_times": initial, "rounds": rounds}


def run(binary, extended=False, leased=False, rekey=False):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-static-") as directory:
            lab.configure(Path(directory))
        common_front(lab)
        up = [(1, INNER[0]), (2, INNER[0])]
        down = [(0, INNER[1]), (0, INNER[2])]
        initial = lab.observe()
        with owner(lab, binary, leased, rekey):
            started = time.monotonic()
            admitted = phase(lab, initial, up)
            reverse = phase(lab, admitted["peers"], down)
            simultaneous = phase(lab, reverse["peers"], up + down)
            rows = [admitted, reverse, simultaneous]
            delayed = None
            if extended:
                time.sleep(16)
                delayed = phase(lab, simultaneous["peers"], up + down)
                rows.append(delayed)
            renewal = None
            if rekey:
                renewal = rekey_phases(lab, rows[-1], up + down, started)
                rows.extend(renewal["rounds"])
            elapsed = time.monotonic() - started
        if len({row["native_shared_endpoint"] for row in rows}) != 1:
            raise ValueError("native endpoint changed")
        expected = (48 if extended else 32) + (16 * len(renewal["rounds"]) if renewal else 0)
        if sum(row["verified_ping_replies"] for row in rows) != expected:
            raise ValueError("incomplete static acceptance")
        return {
            "initial_two_clients": admitted,
            "server_to_both_clients": reverse,
            "simultaneous_inner_pings": simultaneous,
            **({"after_candidate_deadline": delayed} if extended else {}),
            **({"natural_rekey": renewal} if renewal else {}),
            "elapsed_seconds": elapsed,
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
    parser.add_argument("--extended", action="store_true")
    parser.add_argument("--rekey", action="store_true")
    args = parser.parse_args()
    if args.rekey and not args.extended:
        parser.error("--rekey requires --extended")
    revision = command("git", "-C", str(args.reference_tree), "rev-parse", "HEAD",
                       capture=True).decode().strip()
    if revision != REFERENCE:
        raise ValueError("unexpected reference checkout")
    report = {
        "schema": ("awg-native-rekey-pair-v1" if args.rekey else
                   "awg-native-static-lease-pair-v1" if args.extended else "awg-native-static-pair-v1"),
        "reference_revision": revision,
        "revision": command("git", "rev-parse", "HEAD", capture=True).decode().strip(),
        "kernel": command("uname", "-r", capture=True).decode().strip(),
        "profile": "identity-headers-zero-padding",
        "c": run(args.reference.resolve(strict=True), extended=args.extended, rekey=args.rekey),
        "rust": run(args.rust.resolve(strict=True), extended=args.extended, leased=args.extended,
                    rekey=args.rekey),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
