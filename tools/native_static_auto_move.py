#!/usr/bin/env python3
"""Measure natural endpoint recovery using two real isolated WireGuard peers."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

from native_endpoint_probe import INNER, Lab, command
from native_static_pair import common_front, handshake_times, owner
from native_endpoint_relay import CLIENTS, FRONTS
from native_static_move import move
from original_native_server import REFERENCE, parallel_ping, phase, shared_endpoint

RECOVERY_BUDGET = 60.0
PROBE_PAUSE = 0.25
UP = [(1, INNER[0]), (2, INNER[0])]
DOWN = [(0, INNER[1]), (0, INNER[2])]


def recovery_round(lab):
    # A has exactly one measured probe while B independently exchanges
    # four pings in each direction. No privileged state reset or retry
    # hidden inside the measured A probe.
    probe = subprocess.Popen(
        ["ip", "netns", "exec", lab.names[1], "ping", "-n", "-q",
         "-c", "1", "-W", "1", "-w", "2", INNER[0]],
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    try:
        replies_b = sum(parallel_ping(lab, [UP[1], DOWN[1]]))
        output, error = probe.communicate(timeout=4)
        if probe.returncode == 0 and "1 received" in output:
            received = 1
        elif probe.returncode == 1 and "0 received" in output:
            received = 0
        else:
            raise RuntimeError(f"moved-peer probe failed unexpectedly: {output} {error}")
        if replies_b != 8:
            raise ValueError("unmoved-peer ping count mismatch")
        return received, replies_b
    finally:
        if probe.poll() is None:
            probe.kill()
        probe.communicate(timeout=3)


def observe_round(lab, before, backend, initial_times, started):
    received_a, replies_b = recovery_round(lab)
    after = lab.observe()
    times = handshake_times(lab)
    if shared_endpoint(after) != backend:
        raise ValueError("native shared endpoint changed during recovery")
    if times[1] != initial_times[1]:
        raise ValueError("unmoved peer unexpectedly rekeyed")
    for field in ("rx_bytes", "tx_bytes"):
        if after["b"][field] <= before["b"][field]:
            raise ValueError(f"unmoved peer has no {field} growth")
        if received_a and after["a"][field] <= before["a"][field]:
            raise ValueError(f"moved peer has no {field} growth")
    return {
        "elapsed_seconds": time.monotonic() - started,
        "moved_peer_replies": received_a,
        "unmoved_peer_replies": replies_b,
        "handshake_times": times,
        "peers": after,
    }


def move_ip(lab):
    # Replace the first client's underlay source; leave its WG interface,
    # listen port, peer key, inner IP and remote endpoint untouched.
    server_link, client_link = lab.links[0]
    new_ip = "203.0.113.2"
    front_ip = FRONTS[0][0]
    old_ip, old_port = CLIENTS[0]
    lab.ip(0, "addr", "add", "203.0.113.1/30", "dev", server_link)
    lab.ip(1, "addr", "add", new_ip + "/30", "dev", client_link)
    lab.ip(1, "route", "replace", front_ip + "/32", "via", "203.0.113.1",
           "dev", client_link, "src", new_ip)
    lab.ip(1, "addr", "del", old_ip + "/30", "dev", client_link)
    addresses = json.loads(lab.ns(1, "ip", "-j", "addr", "show", "dev",
                                  client_link, capture=True))
    actual = {item["local"] for link in addresses for item in link["addr_info"]
              if item["family"] == "inet"}
    route = json.loads(lab.ns(1, "ip", "-j", "route", "get", front_ip, capture=True))[0]
    port = int(lab.ns(1, "wg", "show", "wg-proof", "listen-port", capture=True))
    if actual != {new_ip} or route.get("prefsrc", route.get("src")) != new_ip:
        raise ValueError("underlay address transition did not take effect")
    if route.get("dev") != client_link or port != old_port:
        raise ValueError("unexpected path or UDP port after IP-only transition")
    return {"old_ip": old_ip, "new_ip": new_ip, "unchanged_port": port,
            "verified_route_source": new_ip}


def wait_for_recovery(lab, before, initial_times, recovery, ip_move=False):
    backend = shared_endpoint(before)
    started = time.monotonic()
    change = move_ip(lab) if ip_move else move(lab)
    rounds = []
    while time.monotonic() - started < RECOVERY_BUDGET:
        row = observe_round(lab, before, backend, initial_times, started)
        rounds.append(row)
        before = row["peers"]
        print("recovery-round " + json.dumps(row, sort_keys=True), flush=True)
        if row["moved_peer_replies"]:
            if row["elapsed_seconds"] > RECOVERY_BUDGET:
                break
            if recovery and row["handshake_times"][0] <= initial_times[0]:
                raise ValueError("Rust moved old session without a fresh handshake")
            if not recovery and (len(rounds) != 1
                                 or row["handshake_times"][0] != initial_times[0]):
                raise ValueError("C did not demonstrate immediate endpoint following")
            return rounds, change
        time.sleep(PROBE_PAUSE)
    raise TimeoutError("no autonomous recovery within 60-second budget")


def run(binary, recovery, ip_move=False):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-auto-move-") as directory:
            lab.configure(Path(directory))
        common_front(lab)
        initial = lab.observe()
        # The existing long fixture lifetime is reused; no route-policy
        # change, peer reset, keepalive configuration, or new socket.
        with owner(lab, binary, leased=recovery, rekey=recovery, rehandshake=recovery,
                   ip_move=ip_move):
            admitted = phase(lab, initial, UP)
            before = phase(lab, admitted["peers"], UP + DOWN)
            initial_times = handshake_times(lab)
            if min(initial_times) <= 0:
                raise ValueError("missing initial handshakes")
            time.sleep(1.1)
            rounds, change = wait_for_recovery(lab, before["peers"], initial_times,
                                               recovery, ip_move)
            recovered = phase(lab, rounds[-1]["peers"], UP + DOWN)
            time.sleep(2)
            stable = phase(lab, recovered["peers"], UP + DOWN)
            final_times = handshake_times(lab)
            if final_times != rounds[-1]["handshake_times"]:
                raise ValueError("unexpected additional handshake after recovery")
            if len({item["native_shared_endpoint"]
                    for item in (admitted, before, recovered, stable)}) != 1:
                raise ValueError("shared backend changed")
        return {
            **({"underlay_change": change} if ip_move else {}),
            "initial_handshakes": initial_times,
            "final_handshakes": final_times,
            "first_verified_recovery_seconds_upper_bound": rounds[-1]["elapsed_seconds"],
            "moved_peer_probes": len(rounds),
            "moved_peer_missed_probes": sum(1 - row["moved_peer_replies"] for row in rounds),
            "unmoved_peer_verified_replies": sum(row["unmoved_peer_replies"] for row in rounds),
            "rounds": rounds,
            "before_move": before,
            "after_recovery": recovered,
            "stable_after_recovery": stable,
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
    parser.add_argument("--ip-move", action="store_true")
    args = parser.parse_args()
    revision = command("git", "-C", str(args.reference_tree), "rev-parse", "HEAD",
                       capture=True).decode().strip()
    if revision != REFERENCE:
        raise ValueError("unexpected reference checkout")
    report = {
        "schema": ("awg-native-autonomous-ip-recovery-pair-v1" if args.ip_move else
                   "awg-native-autonomous-port-recovery-pair-v1"),
        "reference_revision": revision,
        "revision": command("git", "rev-parse", "HEAD", capture=True).decode().strip(),
        "kernel": command("uname", "-r", capture=True).decode().strip(),
        "recovery_budget_seconds": RECOVERY_BUDGET,
        "profile": "identity-headers-zero-padding",
        "c": run(args.reference.resolve(strict=True), False, args.ip_move),
        "rust": run(args.rust.resolve(strict=True), True, args.ip_move),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
