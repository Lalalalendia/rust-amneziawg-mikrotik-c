#!/usr/bin/env python3
"""Independent offered-load and receive accounting for the frozen localhost pilot."""

import argparse
import csv
import errno
import multiprocessing as mp
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import time
from contextlib import closing

from paired_udp import exchange, initiation, peer, profile, ready, usage

NS = 1_000_000_000
DURATION = 2
TAIL_NS = 300_000_000
RATES = (20_000, 80_000, 200_000)
SIZES = (64, 1400)
REPEATS = 2
COLUMNS = (
    "sample", "backend", "direction", "bytes", "target_pps", "planned",
    "attempted", "accepted", "sender_rejected", "skipped_slots", "received",
    "loss", "tail_received", "sender_elapsed_ns", "owner_ticks",
    "owner_window_ns", "idle_ticks", "idle_window_ns", "rss_kib",
    "sender_cpu_ns", "receiver_cpu_ns",
)


def payload(size):
    return bytes([0x59]) * (size - 16)


def frame(word, seq, body):
    return struct.pack("<IIQ", word, 1, seq) + body


def validate(packet, source, expected_source, word, body, seen):
    if source != expected_source or len(packet) != len(body) + 16:
        raise ValueError("unexpected source or length")
    kind, receiver, seq = struct.unpack_from("<IIQ", packet)
    if kind != word or receiver != 1 or packet[16:] != body:
        raise ValueError("corrupt or misdirected payload")
    if not 1 <= seq <= len(seen) or seen[seq - 1]:
        raise ValueError("out-of-range or duplicate sequence")
    seen[seq - 1] = 1


def drain_startup(server, remote):
    deadline = time.monotonic() + 0.05
    while time.monotonic() < deadline:
        readable, _, _ = select.select([server], [], [], max(0, deadline - time.monotonic()))
        if not readable:
            break
        data, source = server.recvfrom(1501)
        if source != remote or data != initiation(100):
            raise ValueError("unexpected startup traffic")


def receive_worker(sock, channel, cpu, expected, word, body, planned):
    os.sched_setaffinity(0, {cpu})
    sock.settimeout(0.02)
    seen = bytearray(planned)
    channel.send("ready")
    end = channel.recv()
    tail = 0
    cpu_start = time.process_time_ns()
    while time.monotonic_ns() < end + TAIL_NS:
        try:
            packet, source = sock.recvfrom(1501)
        except TimeoutError:
            continue
        validate(packet, source, expected, word, body, seen)
        tail += int(time.monotonic_ns() >= end)
    channel.send((seen, tail, time.process_time_ns() - cpu_start))
    channel.close()


def wait_until(deadline):
    while True:
        remain = deadline - time.monotonic_ns()
        if remain <= 0:
            return
        if remain > 250_000:
            time.sleep((remain - 100_000) / NS)


def offer(sock, destination, word, body, rate, start):
    """At most one attempt per scheduled slot; skip late slots, never wait for RX."""
    planned = rate * DURATION
    accepted = bytearray(planned)
    attempted = 0
    next_slot = 0
    end = start + DURATION * NS
    sock.setblocking(False)
    wait_until(start)
    actual_start = time.monotonic_ns()
    cpu_start = time.process_time_ns()
    while next_slot < planned:
        now = time.monotonic_ns()
        if now >= end:
            break
        slot = max(next_slot, (now - start) * rate // NS)
        if slot >= planned:
            break
        deadline = start + (slot * NS + rate - 1) // rate
        if now < deadline:
            wait_until(deadline)
            continue
        data = frame(word, slot + 1, body)
        attempted += 1
        next_slot = slot + 1
        try:
            if sock.sendto(data, destination) != len(data):
                raise ValueError("short UDP send")
        except OSError as error:
            if error.errno not in (errno.EAGAIN, errno.ENOBUFS, errno.EINTR):
                raise
        else:
            accepted[slot] = 1
    wait_until(end)
    return accepted, attempted, time.monotonic_ns() - actual_start, time.process_time_ns() - cpu_start


def collect(proc, sender, receiver, destination, source, words, body, rate, rx_cpu):
    idle_start = time.monotonic_ns()
    idle_before, _ = usage(proc.pid)
    time.sleep(1)
    idle_after, _ = usage(proc.pid)
    idle_elapsed = time.monotonic_ns() - idle_start
    ctx = mp.get_context("fork")
    parent, child = ctx.Pipe()
    worker = ctx.Process(
        target=receive_worker,
        args=(receiver, child, rx_cpu, source, words[1], body, rate * DURATION),
    )
    worker.start()
    child.close()
    try:
        if not parent.poll(3) or parent.recv() != "ready":
            raise RuntimeError("receiver startup failed")
        start = time.monotonic_ns() + 50_000_000
        parent.send(start + DURATION * NS)
        wait_until(start)
        owner_start = time.monotonic_ns()
        before, _ = usage(proc.pid)
        sent, attempted, elapsed, cpu_ns = offer(sender, destination, words[0], body, rate, start)
        after, rss = usage(proc.pid)
        owner_elapsed = time.monotonic_ns() - owner_start
        if not parent.poll(4):
            raise TimeoutError("receiver result")
        seen, tail, receiver_ns = parent.recv()
        worker.join(timeout=3)
        if worker.exitcode != 0 or proc.poll() is not None:
            raise RuntimeError("receiver or owner exited unexpectedly")
        if any(b and not a for a, b in zip(sent, seen, strict=True)):
            raise ValueError("received a sequence that sender did not accept")
        accepted, received = sum(sent), sum(seen)
        planned = rate * DURATION
        return (
            planned, attempted, accepted, attempted - accepted, planned - attempted,
            received, accepted - received, tail, elapsed, after - before,
            owner_elapsed, idle_after - idle_before, idle_elapsed, rss, cpu_ns, receiver_ns,
        )
    finally:
        parent.close()
        if worker.is_alive():
            worker.terminate()
        worker.join(timeout=3)


def measure(binary, backend, cpus, direction, size, rate):
    with closing(peer()) as client, closing(peer()) as server:
        with closing(peer()) as reservation:
            front = reservation.getsockname()
        params = profile(front, server.getsockname())
        # Preserve default C offload settings rather than disable GRO for the primary comparison.
        params.pop("AWG_NO_GRO")
        cmd = ["taskset", "-c", str(cpus[1]), str(binary.resolve())]
        if backend == "rust":
            cmd.extend(str(a[1]) for a in (front, client.getsockname(), server.getsockname()))
        proc = subprocess.Popen(
            cmd, env=params, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        )
        try:
            remote = ready(proc, client, server, front)
            drain_startup(server, remote)
            body = payload(size)
            exchange(client, server, front, remote, frame(4, 0, body), frame(400, 0, body))
            if direction == "outbound":
                return collect(proc, client, server, front, remote, (4, 400), body, rate, cpus[2])
            return collect(proc, server, client, remote, front, (400, 4), body, rate, cpus[2])
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    args = parser.parse_args()
    cpus = sorted(os.sched_getaffinity(0))
    if len(cpus) < 3:
        raise RuntimeError("three logical CPUs required")
    os.sched_setaffinity(0, {cpus[0]})
    print(
        f"sender={cpus[0]} owner={cpus[1]} receiver={cpus[2]} hz={os.sysconf('SC_CLK_TCK')}",
        file=sys.stderr,
    )
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(COLUMNS)
    owners = [("c", args.reference), ("rust", args.rust)]
    for sample in range(REPEATS):
        for size in SIZES:
            for direction in ("outbound", "inbound"):
                for rate in RATES:
                    for backend, binary in owners[::1 if sample % 2 == 0 else -1]:
                        result = measure(binary, backend, cpus, direction, size, rate)
                        writer.writerow([sample, backend, direction, size, rate, *result])
                        sys.stdout.flush()


if __name__ == "__main__":
    main()
