#!/usr/bin/env python3
"""Compare main C/Rust server executables with two C normal adapters."""
import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import time

from native_endpoint_probe import Lab, command
from native_endpoint_relay import CLIENTS, NATIVE
from native_server_initiation_pair import UP, DOWN, reset_native_peers
from native_static_pair import FRONT, common_front, handshake_times
from original_native_server import REFERENCE, phase

LOCAL_FRONT = "127.0.0.1:31830"
WIRE_PORT = 31823
SECONDS = 45


def profile(lab):
    return {
        "AWG_JC": "0", "AWG_JMIN": "1", "AWG_JMAX": "8",
        "AWG_S1": "16", "AWG_S2": "20", "AWG_S3": "0", "AWG_S4": "0",
        **{f"AWG_H{i}": str(100 + i) for i in range(1, 5)},
        "AWG_SERVER_PUB": lab.public[0],
    }


def reference_settings(env, source="random"):
    return {**env, "AWG_AUTO_CPU": "off", "AWG_STATE_FILE": "",
            "AWG_LOG_LEVEL": "error", "AWG_SRC_PORT": source}


@contextmanager
def process(lab, ns, args, env):
    child = subprocess.Popen(
        ["ip", "netns", "exec", lab.names[ns], *args], env=env,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, text=True,
    )
    try:
        until = time.monotonic() + 5
        while time.monotonic() < until:
            if child.poll() is not None:
                out, err = child.communicate()
                raise RuntimeError(f"adapter startup failed: {out} {err}")
            sockets = lab.ns(ns, "ss", "-H", "-uan", capture=True).decode()
            if any(env["AWG_LISTEN"] in row.split() for row in sockets.splitlines()):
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


def server(lab, binary, rust):
    env = {
        **profile(lab),
        "AWG_MODE": "server",
        "AWG_LISTEN": FRONT,
        "AWG_REMOTE": f"{NATIVE[0]}:{NATIVE[1]}",
        "AWG_CLIENT_PUBS": ",".join(lab.public[1:]),
    }
    args = [str(binary)]
    if rust:
        args += ["--experimental-server", "127.0.0.1:0", str(SECONDS),
                 *(f"{host}:{WIRE_PORT}" for host, _ in CLIENTS)]
    else:
        env = reference_settings(env)
    return process(lab, 0, args, env)


def client(lab, reference, index):
    env = {
        **profile(lab),
        "AWG_MODE": "normal",
        "AWG_LISTEN": LOCAL_FRONT,
        "AWG_REMOTE": FRONT,
        "AWG_CLIENT_PUB": lab.public[index],
    }
    return process(lab, index, [str(reference)],
                   reference_settings(env, str(WIRE_PORT)))


def exercise(lab):
    initial = lab.observe()
    up = phase(lab, initial, UP)
    down = phase(lab, up["peers"], DOWN)
    both = phase(lab, down["peers"], UP + DOWN)
    time.sleep(16)
    delayed = phase(lab, both["peers"], UP + DOWN)
    old_times = handshake_times(lab)
    backend = up["native_shared_endpoint"]
    previous = reset_native_peers(lab, backend)
    initiated = phase(lab, previous, DOWN)
    new_times = handshake_times(lab)
    if not all(new > old for old, new in zip(old_times, new_times)):
        raise ValueError("server-first handshake missing")
    final = phase(lab, initiated["peers"], UP + DOWN)
    rows = (up, down, both, delayed, initiated, final)
    if any(row["native_shared_endpoint"] != backend for row in rows):
        raise ValueError("shared backend changed")
    if sum(row["verified_ping_replies"] for row in rows) != 72:
        raise ValueError("incomplete server exchange")
    return {"up": up, "down": down, "both": both, "after_candidate_deadline": delayed,
            "server_first": initiated, "final": final, "verified_ping_replies": 72,
            "old_handshakes": old_times, "new_handshakes": new_times}


def run(reference, binary, rust):
    lab = Lab()
    try:
        lab.setup_network()
        with tempfile.TemporaryDirectory(prefix="awg-server-mvp-") as directory:
            lab.configure(Path(directory))
        common_front(lab)
        for index in (1, 2):
            lab.ns(index, "wg", "set", "wg-proof", "peer", lab.public[0],
                   "endpoint", LOCAL_FRONT)
        with ExitStack() as stack:
            owner = stack.enter_context(server(lab, binary, rust))
            clients = [stack.enter_context(client(lab, reference, index)) for index in (1, 2)]
            # Isolated unknown-source control, never a real external packet.
            lab.ns(0, "python3", "-c",
                   "import socket; s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); "
                   f"s.sendto(b'invalid', ({FRONT.rsplit(':', 1)[0]!r}, {int(FRONT.rsplit(':', 1)[1])}))")
            report = exercise(lab)
            if owner.poll() is not None or any(child.poll() is not None for child in clients):
                raise RuntimeError("adapter exited during traffic acceptance")
            if rust:
                out, err = owner.communicate(timeout=SECONDS + 5)
                if owner.returncode or err or "remaining_sockets=0" not in out:
                    raise RuntimeError(f"server deadline cleanup failed: {out} {err}")
                counters = dict(field.split("=") for field in out.strip().split()[3:])
                if min(int(counters[key]) for key in ("outbound", "inbound", "rejected")) == 0:
                    raise ValueError("missing forwarding or rejection accounting")
                report["rust_forwarding"] = counters
        return report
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
        "schema": "awg-server-mvp-executable-pair-v1",
        "reference_revision": revision,
        "revision": command("git", "rev-parse", "HEAD", capture=True).decode().strip(),
        "kernel": command("uname", "-r", capture=True).decode().strip(),
        "profile": "fixed-nonidentity-headers-handshake-padding",
        "reference_binary_sha256": hashlib.sha256(reference.read_bytes()).hexdigest(),
        "rust_binary_sha256": hashlib.sha256(rust.read_bytes()).hexdigest(),
        "c": run(reference, reference, False),
        "rust": run(reference, rust, True),
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, sort_keys=True), flush=True)


if __name__ == "__main__":
    main()
