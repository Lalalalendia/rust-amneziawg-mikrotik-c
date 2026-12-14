#!/usr/bin/env python3
"""Matched C/Rust/direct duplex pilot, synthetic IPv4 localhost only."""
import argparse
from contextlib import closing, contextmanager
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import time

from duplex_accounting import DURATION, NS, SCENARIOS, idle, overlap, summarize, validate_matrix
from native_udp_driver import read_result, spawn
from packet_flow_open_loop import drain_startup, drop_delta, frame, owner_udp_drops, payload, udp_drops
from packet_flow_topology import choose_cpus
from paired_udp import exchange, peer, profile, ready, usage

SIZES = (64, 1400)
REPEATS = 2
BACKENDS = ("direct", "c", "rust", "rust_wait")
MARKERS = (0x59, 0xA6)


@contextmanager
def route(backend, binary, client, server, cpu, size):
    if backend == "direct":
        yield None, server.getsockname(), client.getsockname(), (4, 4)
        return
    with closing(peer()) as reservation:
        front = reservation.getsockname()
    params = profile(front, server.getsockname())
    params.pop("AWG_NO_GRO")
    if backend == "rust_wait":
        params["AWG_TEST_WAIT"] = "1"
    cmd = ["taskset", "-c", str(cpu), str(binary.resolve())]
    if backend != "c":
        cmd.extend(str(a[1]) for a in (front, client.getsockname(), server.getsockname()))
    proc = subprocess.Popen(cmd, env=params, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
    try:
        remote = ready(proc, client, server, front)
        drain_startup(server, remote)
        body = payload(size)
        exchange(client, server, front, remote, frame(4, 0, body), frame(400, 0, body))
        yield proc, front, remote, (4, 400)
        if proc.poll() is not None:
            raise RuntimeError("owner exited during measurement")
    finally:
        if proc.poll() is None:
            proc.terminate()
        try:
            proc.wait(timeout=3)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
            raise


def assert_empty(sock):
    # Python's timeout-mode recvfrom can perform a readiness wait even
    # when MSG_DONTWAIT is supplied. Inspect only after child exit.
    timeout = sock.gettimeout()
    sock.setblocking(False)
    try:
        try:
            sock.recvfrom(1501)
        except BlockingIOError:
            return
        raise ValueError("unexpected datagram after measurement")
    finally:
        sock.settimeout(timeout)


def launch(binary, flow, size, duration, start, cpus, children):
    sender, receiver, destination, source, words, rate, marker = flow
    planned = rate * duration
    # Receivers are started first by the caller across both directions.
    rx = spawn(binary, "receive", receiver, source, words[1], size, planned,
               rate, start, cpus[2], marker=marker)
    children.append(rx)
    return rx


def launch_sender(binary, flow, size, duration, start, cpus, children):
    sender, _, destination, _, words, rate, marker = flow
    tx = spawn(binary, "send", sender, destination, words[0], size, rate * duration,
               rate, start, cpus[0], marker=marker)
    children.append(tx)
    return tx


def wait_until(target):
    time.sleep(max(0, (target - time.monotonic_ns()) / NS))


def sample_owner(proc, start, end):
    wait_until(start)
    before_time = time.monotonic_ns()
    before = usage(proc.pid) if proc else None
    wait_until(end)
    after = usage(proc.pid) if proc else None
    elapsed = time.monotonic_ns() - before_time
    if before is None:
        return {"owner_ticks": None, "owner_end_rss_kib": None, "owner_window_ns": elapsed}
    ticks = after[0] - before[0]
    if ticks < 0 or after[1] <= 0:
        raise ValueError("invalid owner resource observation")
    return {"owner_ticks": ticks, "owner_end_rss_kib": after[1], "owner_window_ns": elapsed}


def collect(binary, flows, size, duration, cpus, proc):
    children = []
    results = []
    # All four native processes share a future CLOCK_MONOTONIC start/end.
    # Sender CPU is shared by the two senders, receiver CPU by two receivers.
    start = time.monotonic_ns() + 800_000_000
    end = start + duration * NS
    try:
        receivers = [
            launch(binary, f, size, duration, start, cpus, children) if f[5] else None
            for f in flows
        ]
        senders = [
            launch_sender(binary, f, size, duration, start, cpus, children) if f[5] else None
            for f in flows
        ]
        if time.monotonic_ns() >= start:
            raise RuntimeError("driver startup exceeded common start deadline")
        owner = sample_owner(proc, start, end)
        for flow, tx, rx in zip(flows, senders, receivers, strict=True):
            rate = flow[5]
            if not rate:
                results.append(idle(duration))
                continue
            tx_stats, sent = read_result(tx, rate * duration, 3)
            rx_stats, seen = read_result(rx, rate * duration, 2)
            results.append(summarize(rate, duration, tx_stats, sent, rx_stats, seen))
        for flow in flows:
            assert_empty(flow[1])
        return results, owner
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
            child.communicate(timeout=3)


def measure(native, backend, binary, cpus, size, rates, duration=DURATION):
    with closing(peer()) as client, closing(peer()) as server:
        with route(backend, binary, client, server, cpus[1], size) as (proc, front, remote, words):
            flows = (
                (client, server, front, remote, words, rates[0], MARKERS[0]),
                (server, client, remote, front, words[::-1], rates[1], MARKERS[1]),
            )
            receiver_inodes = [os.fstat(f[1].fileno()).st_ino for f in flows]
            before = [udp_drops("self", {inode}) for inode in receiver_inodes]
            owner_before = owner_udp_drops(proc.pid) if proc else {}
            directions, owner = collect(native, flows, size, duration, cpus, proc)
            for direction, inode, prior in zip(directions, receiver_inodes, before, strict=True):
                direction["receiver_rx_drop_delta"] = drop_delta(prior, udp_drops("self", {inode}))
            owner["owner_ipv4_rx_drop_delta"] = (
                drop_delta(owner_before, owner_udp_drops(proc.pid)) if proc else None
            )
            owner["owner_ipv4_udp_sockets"] = len(owner_before) if proc else None
            outbound, inbound = directions
            common = overlap(outbound, inbound)
            lost = outbound["loss"] + inbound["loss"]
            drops = [d["receiver_rx_drop_delta"] for d in directions]
            if proc:
                drops.append(owner["owner_ipv4_rx_drop_delta"])
            residual = lost - sum(drops)
            return {
                "backend": backend,
                "native_bytes": size,
                "duration_seconds": duration,
                "outbound": outbound,
                "inbound": inbound,
                "overlap_100ms_buckets": common,
                "combined_received_in_window_pps": sum(
                    d["received_in_window_pps"] for d in directions
                ),
                "combined_loss": lost,
                "aggregate_unattributed_loss": residual if min(drops) >= 0 and residual >= 0 else None,
                **owner,
            }


def wrong_marker_control(native, cpus):
    """The actual native receiver must reject a different stream's payload."""
    children = []
    with closing(peer()) as sender, closing(peer()) as receiver:
        start = time.monotonic_ns() + 500_000_000
        try:
            rx = spawn(native, "receive", receiver, sender.getsockname(), 4,
                       64, 10, 10, start, cpus[2], marker=MARKERS[1],
                       stderr=subprocess.PIPE)
            children.append(rx)
            tx = spawn(native, "send", sender, receiver.getsockname(), 4,
                       64, 10, 10, start, cpus[0], marker=MARKERS[0])
            children.append(tx)
            _, sent = read_result(tx, 10, 3)
            if not any(sent):
                raise ValueError("wrong-marker control had no accepted sends")
            output, diagnostic = rx.communicate(timeout=6)
            if (rx.returncode != 1 or output
                    or diagnostic.strip() != b"native UDP probe: payload corruption"):
                raise ValueError(f"unexpected wrong-marker outcome: {diagnostic!r}")
        finally:
            for child in children:
                if child.poll() is None:
                    child.kill()
                child.communicate(timeout=3)
    print("Native wrong-marker rejection: PASS", flush=True)


def selftest(native, cpus):
    row = measure(native, "direct", None, cpus, 64, (1000, 1000), duration=1)
    for direction in (row["outbound"], row["inbound"]):
        if direction["accepted"] < 900 or direction["received"] != direction["accepted"]:
            raise ValueError("low-rate duplex calibration failed")
    if row["overlap_100ms_buckets"] < 1:
        raise ValueError("no simultaneous accepted slots in calibration")
    print("Direct duplex low-rate calibration: PASS", flush=True)
    wrong_marker_control(native, cpus)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--native", type=Path, required=True)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    cpus = choose_cpus()
    os.sched_setaffinity(0, {cpus[0]})
    binaries = {"direct": None, "c": args.reference, "rust": args.rust, "rust_wait": args.rust}
    selftest(args.native, cpus)
    rows = []
    for repeat in range(REPEATS):
        order = BACKENDS if repeat % 2 == 0 else BACKENDS[::-1]
        for size in SIZES:
            for name, rates in SCENARIOS.items():
                for backend in order:
                    row = measure(args.native, backend, binaries[backend], cpus, size, rates)
                    row.update(repeat=repeat, scenario=name)
                    rows.append(row)
                    print(json.dumps(row, sort_keys=True), flush=True)
    validate_matrix(rows, BACKENDS, SIZES, REPEATS)
    report = {
        "schema": "awg-duplex-pilot-v1",
        "revision": subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip(),
        "cpu_assignment": {"senders": cpus[0], "owner": cpus[1], "receivers": cpus[2]},
        "clock_ticks_per_second": os.sysconf("SC_CLK_TCK"),
        "sha256": {"native": sha(args.native), "reference": sha(args.reference), "rust": sha(args.rust)},
        "samples": rows,
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
