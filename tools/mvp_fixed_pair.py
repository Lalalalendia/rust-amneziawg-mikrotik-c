#!/usr/bin/env python3
"""Real kernel WireGuard through the main Rust binary and frozen C adapter."""
import argparse
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

from native_endpoint_probe import INNER, Lab, command
from native_endpoint_relay import CLIENTS, FRONTS, NATIVE
from original_native_server import REFERENCE, parallel_ping

LOCAL_FRONT = "127.0.0.1:31830"
LOCAL_PEER = f"127.0.0.1:{CLIENTS[0][1]}"
WIRE_FRONT = f"{FRONTS[0][0]}:{FRONTS[0][1]}"
WIRE_SOURCE = f"{CLIENTS[0][0]}:31823"
NATIVE_SERVER = f"{NATIVE[0]}:{NATIVE[1]}"
SECONDS = 20


def values(lab, normal):
    return {
        "AWG_MODE": "normal" if normal else "reverse",
        "AWG_LISTEN": LOCAL_FRONT if normal else WIRE_FRONT,
        "AWG_REMOTE": WIRE_FRONT if normal else NATIVE_SERVER,
        "AWG_JC": "0", "AWG_JMIN": "1", "AWG_JMAX": "8",
        "AWG_S1": "16", "AWG_S2": "20", "AWG_S3": "0", "AWG_S4": "0",
        **{f"AWG_H{i}": str(100 + i) for i in range(1, 5)},
        "AWG_SERVER_PUB": lab.public[0], "AWG_CLIENT_PUB": lab.public[1],
    }


def start_arguments(binary, lab, normal, rust):
    env = values(lab, normal)
    args = [str(binary)]
    if rust:
        args += ["--experimental-fixed", LOCAL_PEER if normal else WIRE_SOURCE,
                 WIRE_SOURCE if normal else "127.0.0.1:0", str(SECONDS)]
    else:
        env.update({"AWG_AUTO_CPU": "off", "AWG_STATE_FILE": "",
                    "AWG_LOG_LEVEL": "error", "AWG_SRC_PORT": "31823" if normal else "random"})
    return args, env


@contextmanager
def process(lab, binary, normal, rust):
    args, env = start_arguments(binary, lab, normal, rust)
    ns = 1 if normal else 0
    child = subprocess.Popen(
        ["ip", "netns", "exec", lab.names[ns], *args], env=env,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, text=True,
    )
    try:
        until = time.monotonic() + 5
        listen = env["AWG_LISTEN"]
        while time.monotonic() < until:
            if child.poll() is not None:
                out, err = child.communicate()
                raise RuntimeError(f"adapter startup failed: {out} {err}")
            sockets = lab.ns(ns, "ss", "-H", "-uan", capture=True).decode()
            if any(listen in row.split() for row in sockets.splitlines()):
                break
            time.sleep(0.05)
        else:
            raise TimeoutError("adapter did not bind")
        yield child
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=3)
        child.communicate()


def exchange(lab, before, paths):
    replies = parallel_ping(lab, paths)
    after = lab.observe()
    if not after["a"]["has_completed_handshake"] or after["b"]["has_completed_handshake"]:
        raise ValueError("unexpected kernel handshake state")
    for field in ("rx_bytes", "tx_bytes"):
        if after["a"][field] <= before["a"][field]:
            raise ValueError(f"no authenticated {field} growth")
        if after["b"][field] != before["b"][field]:
            raise ValueError("unrelated peer received traffic")
    return {"verified_ping_replies": sum(replies), "peers": after}


def run(reference, rust, rust_normal):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-mvp-") as directory:
            lab.configure(Path(directory))
        lab.ns(1, "wg", "set", "wg-proof", "peer", lab.public[0],
               "endpoint", LOCAL_FRONT)
        normal = rust if rust_normal else reference
        reverse = reference if rust_normal else rust
        initial = lab.observe()
        with process(lab, reverse, False, not rust_normal) as back:
            with process(lab, normal, True, rust_normal) as front:
                up = exchange(lab, initial, [(1, INNER[0])])
                down = exchange(lab, up["peers"], [(0, INNER[1])])
                both = exchange(lab, down["peers"], [(1, INNER[0]), (0, INNER[1])])
                candidate = front if rust_normal else back
                if candidate.poll() is not None:
                    raise RuntimeError("Rust exited before traffic acceptance")
                out, err = candidate.communicate(timeout=SECONDS + 5)
                if candidate.returncode or err or "remaining_sockets=0" not in out:
                    raise RuntimeError(f"Rust deadline cleanup failed: {out} {err}")
                counters = dict(field.split("=") for field in out.strip().split()[3:])
                if min(int(counters["outbound"]), int(counters["inbound"])) == 0:
                    raise ValueError("Rust did not report both forwarding directions")
                other = back if rust_normal else front
                if other.poll() is not None:
                    raise RuntimeError("C reference exited early")
        return {"up": up, "down": down, "simultaneous": both,
                "verified_ping_replies": sum(x["verified_ping_replies"] for x in (up, down, both)),
                "rust_forwarding": counters}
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
    reference = args.reference.resolve(strict=True)
    rust = args.rust.resolve(strict=True)
    report = {
        "schema": "awg-fixed-mvp-real-kernel-pair-v1",
        "reference_revision": revision,
        "revision": command("git", "rev-parse", "HEAD", capture=True).decode().strip(),
        "kernel": command("uname", "-r", capture=True).decode().strip(),
        "profile": "fixed-nonidentity-headers-handshake-padding",
        "reference_binary_sha256": hashlib.sha256(reference.read_bytes()).hexdigest(),
        "rust_binary_sha256": hashlib.sha256(rust.read_bytes()).hexdigest(),
        "rust_normal_c_reverse": run(reference, rust, True),
        "c_normal_rust_reverse": run(reference, rust, False),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
