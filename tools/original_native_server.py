#!/usr/bin/env python3
"""Frozen C server against two real kernel WireGuard clients in isolated namespaces."""
import argparse
from contextlib import contextmanager
import hashlib
import ipaddress
import json
from pathlib import Path
import subprocess
import tempfile
import time

from native_endpoint_probe import INNER, LABELS, Lab, command
from native_endpoint_relay import CLIENTS, FRONTS, NATIVE

REFERENCE = "299ed4f8fea83c85a96f3096c50a36eda74a0e95"
MOVED_PORT = 31822
PING_COUNT = 4


def config(lab):
    # Identity headers and zero padding: actual kernel WG peers need no AWG
    # implementation. Routing is exercised, not obfuscation compatibility.
    return {
        "AWG_MODE": "server",
        "AWG_LISTEN": f"0.0.0.0:{FRONTS[0][1]}",
        "AWG_REMOTE": f"{NATIVE[0]}:{NATIVE[1]}",
        "AWG_JC": "0", "AWG_JMIN": "1", "AWG_JMAX": "8",
        **{f"AWG_H{i}": str(i) for i in range(1, 5)},
        **{f"AWG_S{i}": "0" for i in range(1, 5)},
        "AWG_SERVER_PUB": lab.public[0],
        "AWG_CLIENT_PUBS": ",".join(lab.public[1:]),
        "AWG_AUTO_CPU": "off",
        "AWG_STATE_FILE": "",
        "AWG_LOG_LEVEL": "error",
    }


@contextmanager
def owner(lab, binary):
    # The wildcard is confined to the newly created isolated namespace.
    process = subprocess.Popen(
        ["ip", "netns", "exec", lab.names[0], str(binary)],
        env=config(lab), stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        until = time.monotonic() + 5
        port = f"0.0.0.0:{FRONTS[0][1]}"
        while time.monotonic() < until:
            if process.poll() is not None:
                raise RuntimeError(f"reference startup exited: {process.returncode}")
            sockets = lab.ns(0, "ss", "-H", "-lun", capture=True).decode()
            if any(port in row.split() for row in sockets.splitlines()):
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("reference listener startup")
        yield process
        if process.poll() is not None:
            raise RuntimeError("reference exited during acceptance")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=3)
                raise


def parallel_ping(lab, paths):
    """Bounded independent ICMP exchanges, not a paced UDP throughput test."""
    children = []
    try:
        for ns, target in paths:
            children.append(subprocess.Popen(
                ["ip", "netns", "exec", lab.names[ns], "ping", "-n", "-q",
                 "-c", str(PING_COUNT), "-i", "0.2", "-W", "3", "-w", "12", target],
                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            ))
        reports = []
        for child in children:
            output, error = child.communicate(timeout=15)
            if child.returncode or f"{PING_COUNT} received" not in output:
                raise RuntimeError(f"tunneled ping failed: {output} {error}")
            reports.append(PING_COUNT)
        return reports
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
            child.communicate(timeout=3)


def shared_endpoint(observation):
    a, b = [observation[label]["endpoint"] for label in LABELS]
    if a != b:
        raise ValueError("reference native endpoints were not shared")
    host, separator, port = a.rpartition(":")
    if not separator or ipaddress.ip_address(host) != ipaddress.ip_address(NATIVE[0]):
        raise ValueError("reference did not use the expected local native address")
    if not 0 < int(port) <= 65535:
        raise ValueError("invalid native endpoint port")
    return a


def verify_growth(before, after):
    for label in LABELS:
        if not after[label]["has_completed_handshake"]:
            raise ValueError(f"{label}: no native handshake")
        for field in ("rx_bytes", "tx_bytes"):
            if after[label][field] <= before[label][field]:
                raise ValueError(f"{label}: no authenticated {field} growth")


def phase(lab, before, paths):
    replies = parallel_ping(lab, paths)
    after = lab.observe()
    verify_growth(before, after)
    return {
        "verified_ping_replies": sum(replies),
        "flows": len(paths),
        "native_shared_endpoint": shared_endpoint(after),
        "peers": after,
    }


def run(lab, binary):
    up = [(1, INNER[0]), (2, INNER[0])]
    down = [(0, INNER[1]), (0, INNER[2])]
    initial = lab.observe()
    with owner(lab, binary):
        admitted = phase(lab, initial, up)
        reverse = phase(lab, admitted["peers"], down)
        simultaneous = phase(lab, reverse["peers"], up + down)
        # Rebind only the first client's native UDP listen port. No peer
        # key, endpoint configuration or proxy state is reset.
        lab.ns(1, "wg", "set", "wg-proof", "listen-port", str(MOVED_PORT))
        actual = lab.ns(1, "wg", "show", "wg-proof", "listen-port", capture=True)
        if int(actual) != MOVED_PORT:
            raise ValueError("client port change did not take effect")
        moved = phase(lab, simultaneous["peers"], up)
        after_move = phase(lab, moved["peers"], down)
        phases = {
            "initial_two_clients": admitted,
            "server_to_both_clients": reverse,
            "simultaneous_inner_pings": simultaneous,
            "client_a_port_change": moved,
            "server_to_both_after_change": after_move,
        }
        if len({item["native_shared_endpoint"] for item in phases.values()}) != 1:
            raise ValueError("reference native endpoint changed during the fixture")
        return phases


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--reference-tree", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    revision = command("git", "-C", str(args.reference_tree), "rev-parse", "HEAD",
                       capture=True).decode().strip()
    if revision != REFERENCE:
        raise ValueError("unexpected reference checkout")
    binary = args.reference.resolve(strict=True)
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-reference-") as directory:
            lab.configure(Path(directory))
        phases = run(lab, binary)
        report = {
            "schema": "awg-original-native-server-v1",
            "reference_revision": revision,
            "reference_binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
            "kernel": command("uname", "-r", capture=True).decode().strip(),
            "profile": "identity-headers-zero-padding",
            "client_a_initial_port": CLIENTS[0][1],
            "client_a_changed_port": MOVED_PORT,
            "phases": phases,
        }
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report, sort_keys=True), flush=True)
    finally:
        lab.cleanup()


if __name__ == "__main__":
    main()
