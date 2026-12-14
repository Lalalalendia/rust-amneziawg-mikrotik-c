#!/usr/bin/env python3
"""Isolated kernel WireGuard endpoint evidence, not a proxy throughput test."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile

from native_endpoint_relay import CLIENTS, FRONTS, LANE_PORTS, NATIVE, SHARED_PORT

INNER = ("10.77.0.1", "10.77.0.2", "10.77.0.3")
LABELS = ("a", "b")
RELAY = Path(__file__).with_name("native_endpoint_relay.py").resolve()


def command(*args, capture=False, input_bytes=None, check=True):
    return subprocess.run(
        args, input=input_bytes, stdout=subprocess.PIPE if capture else subprocess.DEVNULL,
        check=check, timeout=20,
    ).stdout


class Lab:
    def __init__(self):
        tag = f"{os.getpid():x}"
        self.names = [f"awgproof-{tag}-{name}" for name in ("s", *LABELS)]
        self.links = [(f"ap{tag}{i}a", f"ap{tag}{i}b") for i in range(2)]
        self.created = []
        self.public = []

    def ip(self, ns, *args):
        command("ip", "-n", self.names[ns], *args)

    def ns(self, ns, *args, **kwargs):
        return command("ip", "netns", "exec", self.names[ns], *args, **kwargs)

    def setup_network(self):
        for name in self.names:
            command("ip", "netns", "add", name)
            self.created.append(name)
        for ns in range(3):
            self.ip(ns, "link", "set", "lo", "up")
        for i, (left, right) in enumerate(self.links):
            command("ip", "link", "add", left, "type", "veth", "peer", "name", right)
            command("ip", "link", "set", left, "netns", self.names[0])
            command("ip", "link", "set", right, "netns", self.names[i + 1])
            self.ip(0, "addr", "add", FRONTS[i][0] + "/30", "dev", left)
            self.ip(i + 1, "addr", "add", CLIENTS[i][0] + "/30", "dev", right)
            self.ip(0, "link", "set", left, "up")
            self.ip(i + 1, "link", "set", right, "up")
        for ns, address in enumerate(INNER):
            self.ip(ns, "link", "add", "wg-proof", "type", "wireguard")
            self.ip(ns, "addr", "add", address + "/24", "dev", "wg-proof")

    def configure(self, directory):
        for ns in range(3):
            private = command("wg", "genkey", capture=True)
            public = command("wg", "pubkey", capture=True, input_bytes=private).decode().strip()
            self.public.append(public)
            keyfile = directory / f"private-{ns}"
            with keyfile.open("xb") as file:
                os.fchmod(file.fileno(), 0o600)
                file.write(private)
            del private
            port = NATIVE[1] if ns == 0 else CLIENTS[ns - 1][1]
            try:
                self.ns(ns, "wg", "set", "wg-proof", "private-key", str(keyfile),
                        "listen-port", str(port))
            finally:
                keyfile.unlink()
        for i, client in enumerate(self.public[1:]):
            self.ns(0, "wg", "set", "wg-proof", "peer", client,
                    "allowed-ips", INNER[i + 1] + "/32")
            self.ns(i + 1, "wg", "set", "wg-proof", "peer", self.public[0],
                    "allowed-ips", INNER[0] + "/32",
                    "endpoint", f"{FRONTS[i][0]}:{FRONTS[i][1]}")
        for ns in range(3):
            self.ip(ns, "link", "set", "wg-proof", "up")

    def peer_field(self, field):
        # Never use 'dump' or query private/preshared-key fields.
        if field not in ("endpoints", "latest-handshakes", "transfer"):
            raise ValueError("unsupported diagnostic field")
        result = self.ns(0, "wg", "show", "wg-proof", field, capture=True)
        rows = [line.split() for line in result.decode().splitlines()]
        values = {row[0]: row[1:] for row in rows}
        if len(rows) != 2 or values.keys() != set(self.public[1:]):
            raise ValueError("unexpected kernel peer set")
        return [values[key] for key in self.public[1:]]

    def observe(self):
        endpoints = self.peer_field("endpoints")
        handshakes = self.peer_field("latest-handshakes")
        transfer = self.peer_field("transfer")
        return {
            label: {
                "endpoint": endpoints[i][0],
                "has_completed_handshake": int(handshakes[i][0]) > 0,
                "rx_bytes": int(transfer[i][0]),
                "tx_bytes": int(transfer[i][1]),
            }
            for i, label in enumerate(LABELS)
        }

    def ping(self, index):
        self.ns(index + 1, "ping", "-n", "-q", "-c", "2", "-W", "3",
                "-w", "10", INNER[0])

    def cleanup(self):
        for name in reversed(self.created):
            command("ip", "netns", "delete", name, check=False)
        # Also remove a partly constructed pair if setup failed before moving it.
        for pair in self.links:
            for name in pair:
                subprocess.run(["ip", "link", "delete", name], check=False,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=10)


def expect(process, value):
    if not select.select([process.stdout], [], [], 5)[0]:
        raise TimeoutError("relay control deadline")
    if process.stdout.readline().strip() != value:
        raise RuntimeError("unexpected relay control response")


@contextmanager
def relay(lab, mode):
    process = subprocess.Popen(
        ["ip", "netns", "exec", lab.names[0], sys.executable, "-u", str(RELAY), mode],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    )
    try:
        expect(process, "ready")
        yield process
    finally:
        if process.poll() is None:
            try:
                process.stdin.write("stop\n")
                process.stdin.flush()
                process.wait(timeout=3)
            except (BrokenPipeError, subprocess.TimeoutExpired):
                process.kill()
                process.wait(timeout=3)
        process.stdin.close()
        process.stdout.close()


def phase(lab, mode):
    ports = (SHARED_PORT, SHARED_PORT) if mode == "shared" else LANE_PORTS
    before = lab.observe()
    with relay(lab, mode) as process:
        for index, label in enumerate(LABELS):
            process.stdin.write(f"{index}\n")
            process.stdin.flush()
            expect(process, "selected")
            lab.ping(index)
            current = lab.observe()[label]
            if (not current["has_completed_handshake"]
                    or current["endpoint"] != f"127.0.0.1:{ports[index]}"
                    or current["rx_bytes"] <= before[label]["rx_bytes"]
                    or current["tx_bytes"] <= before[label]["tx_bytes"]):
                raise ValueError(f"{mode}: no authenticated endpoint evidence for {label}")
        final = lab.observe()
        if process.poll() is not None:
            raise RuntimeError("relay exited during experiment")
    if [final[label]["endpoint"] for label in LABELS] != [
        f"127.0.0.1:{port}" for port in ports
    ]:
        raise ValueError(f"{mode}: final endpoints do not match lane assignment")
    return final


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if os.geteuid() != 0:
        raise RuntimeError("root required for isolated Linux network namespaces")
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-proof-") as directory:
            lab.configure(Path(directory))
        shared = phase(lab, "shared")
        separate = phase(lab, "separate")
        report = {
            "schema": "awg-native-endpoint-evidence-v1",
            "scope": "real Linux kernel WireGuard; two synthetic lab peers; sequential ping",
            "kernel": command("uname", "-r", capture=True).decode().strip(),
            "wireguard_tools": command("wg", "--version", capture=True).decode().strip(),
            "shared_backend": shared,
            "separate_backend_lanes": separate,
        }
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report, sort_keys=True), flush=True)
    finally:
        lab.cleanup()


if __name__ == "__main__":
    main()
