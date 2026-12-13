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
    "sender_cpu_ns", "receiver_cpu_ns", "owner_udp_sockets",
    "owner_rx_drop_delta", "receiver_rx_drop_delta", "unattributed_loss",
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


def ready_identity(process, client, server, front):
    server.settimeout(0.1)
    for _ in range(20):
        if process.poll() is not None:
            raise RuntimeError("owner exited during startup")
        client.sendto(initiation(1), front)
        try:
            wire, remote = server.recvfrom(1501)
        except TimeoutError:
            continue
        if wire != initiation(1) or remote[0] != "127.0.0.1":
            raise ValueError("unexpected identity startup datagram")
        server.settimeout(1)
        return remote
    raise TimeoutError("identity startup")


def udp_drops(pid, inodes):
    """Read IPv4 UDP socket drop counters, joined by stable socket inode."""
    rows = Path(f"/proc/{pid}/net/udp").read_text().splitlines()[1:]
    result = {}
    for row in rows:
        fields = row.split()
        inode = int(fields[9])
        if inode in inodes:
            result[inode] = int(fields[-1])
    return result


def owner_udp_drops(pid):
    inodes = set()
    for fd in Path(f"/proc/{pid}/fd").iterdir():
        try:
            target = os.readlink(fd)
        except FileNotFoundError:
            continue
        if target.startswith("socket:[") and target.endswith("]"):
            inodes.add(int(target[8:-1]))
    return udp_drops(pid, inodes)


def drop_delta(before, after):
    if not before or before.keys() != after.keys():
        return -1
    if any(after[k] < before[k] for k in before):
        return -1
    return sum(after[k] - before[k] for k in before)


def drain_startup(server, remote, word=100):
    deadline = time.monotonic() + 0.05
    while time.monotonic() < deadline:
        readable, _, _ = select.select([server], [], [], max(0, deadline - time.monotonic()))
        if not readable:
            break
        data, source = server.recvfrom(1501)
        if source != remote or data != initiation(word):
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


def transfer_python(proc, sender, receiver, destination, source, words, body, rate, rx_cpu):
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
        return (sent, attempted, elapsed, cpu_ns, seen, tail, receiver_ns,
                before, after, rss, owner_elapsed)
    finally:
        parent.close()
        if worker.is_alive():
            worker.terminate()
        worker.join(timeout=3)


def collect(proc, sender, receiver, destination, source, words, body, rate, rx_cpu, native=None, source_gso=False):
    idle_start = time.monotonic_ns()
    idle_before, _ = usage(proc.pid)
    time.sleep(1)
    idle_after, _ = usage(proc.pid)
    idle_elapsed = time.monotonic_ns() - idle_start
    owner_drops_before = owner_udp_drops(proc.pid)
    receiver_inode = os.fstat(receiver.fileno()).st_ino
    receiver_drops_before = udp_drops("self", {receiver_inode})
    if native is None:
        if source_gso:
            raise ValueError("grouped source requires native probe")
        result = transfer_python(proc, sender, receiver, destination, source, words, body, rate, rx_cpu)
    else:
        from native_udp_driver import run_native
        result = run_native(native, sender, receiver, destination, source, words,
                            len(body) + 16, rate, DURATION, min(os.sched_getaffinity(0)),
                            rx_cpu, proc.pid, usage, source_gso=source_gso)
    (sent, attempted, elapsed, cpu_ns, seen, tail, receiver_ns,
     before, after, rss, owner_elapsed) = result
    if proc.poll() is not None:
        raise RuntimeError("owner exited during measurement")
    if any(b and not a for a, b in zip(sent, seen, strict=True)):
        raise ValueError("received a sequence that sender did not accept")
    accepted, received = sum(sent), sum(seen)
    planned = rate * DURATION
    lost = accepted - received
    owner_drop = drop_delta(owner_drops_before, owner_udp_drops(proc.pid))
    receiver_drop = drop_delta(receiver_drops_before, udp_drops("self", {receiver_inode}))
    residual = lost - owner_drop - receiver_drop
    if owner_drop < 0 or receiver_drop < 0 or residual < 0:
        residual = -1
    return (
        planned, attempted, accepted, attempted - accepted, planned - attempted,
        received, lost, tail, elapsed, after - before,
        owner_elapsed, idle_after - idle_before, idle_elapsed, rss, cpu_ns, receiver_ns,
        len(owner_drops_before), owner_drop, receiver_drop, residual,
    )


def measure(binary, backend, cpus, direction, size, rate, identity=False, native=None):
    with closing(peer()) as client, closing(peer()) as server:
        with closing(peer()) as reservation:
            front = reservation.getsockname()
        params = profile(front, server.getsockname())
        # Preserve default C offload settings rather than disable GRO for the primary comparison.
        params.pop("AWG_NO_GRO")
        if identity:
            params.update({f"AWG_H{i}": str(i) for i in range(1, 5)})
        cmd = ["taskset", "-c", str(cpus[1]), str(binary.resolve())]
        if backend == "wait":
            params["AWG_TEST_WAIT"] = "1"
        if backend == "batch_wait":
            params["AWG_TEST_BATCH_WAIT"] = "1"
        if backend in ("mapped_batch_wait", "mapped_batch_drain"):
            params["AWG_TEST_BATCH_MAP"] = "1"
        if backend == "mapped_batch_drain":
            params["AWG_TEST_BATCH_DRAIN"] = "1"
        if backend == "inplace_batch_wait":
            params["AWG_TEST_BATCH_INPLACE"] = "1"
        if backend != "c":
            cmd.extend(str(a[1]) for a in (front, client.getsockname(), server.getsockname()))
        proc = subprocess.Popen(
            cmd, env=params, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
        )
        try:
            prime = ready_identity if identity else ready
            remote = prime(proc, client, server, front)
            drain_startup(server, remote, 1 if identity else 100)
            body = payload(size)
            wire_word = 4 if identity else 400
            exchange(client, server, front, remote, frame(4, 0, body), frame(wire_word, 0, body))
            if direction == "outbound":
                return collect(proc, client, server, front, remote, (4, wire_word), body, rate, cpus[2], native)
            return collect(proc, server, client, remote, front, (wire_word, 4), body, rate, cpus[2], native)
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
    parser.add_argument("--relay", type=Path, help="add codec-free Rust relay; use identity profile")
    parser.add_argument("--wait", action="store_true", help="compare Rust readiness wait")
    parser.add_argument("--batch", type=Path, help="compare codec-free batch busy and wait")
    parser.add_argument("--native-driver", type=Path, help="use native paced sender and batched receiver")
    parser.add_argument("--mapped-batch", action="store_true", help="compare real codec in batch wait mode")
    parser.add_argument("--fixed-headers", action="store_true", help="use H1-H4 100/200/300/400 in mapped comparison")
    parser.add_argument("--inplace-batch", action="store_true", help="compare checked in-place transport with copying batch")
    parser.add_argument("--drain", action="store_true", help="include bounded direction drain")
    args = parser.parse_args()
    if args.drain and not args.mapped_batch:
        parser.error("--drain requires --mapped-batch")
    if args.inplace_batch and not args.mapped_batch:
        parser.error("--inplace-batch requires --mapped-batch")
    if args.mapped_batch and (not args.batch or not args.native_driver):
        parser.error("--mapped-batch requires --batch and --native-driver")
    if args.fixed_headers and not args.mapped_batch:
        parser.error("--fixed-headers requires --mapped-batch")
    from packet_flow_topology import choose_cpus

    cpus = choose_cpus()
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
    if args.relay:
        owners.append(("relay", args.relay))
    if args.wait:
        owners.append(("wait", args.rust))
    if args.batch:
        owners.extend([("batch", args.batch), ("batch_wait", args.batch)])
    rates = (200_000, 350_000) if args.batch else RATES
    identity = bool(args.relay or args.wait or args.batch)
    if args.mapped_batch:
        owners = [("c", args.reference), ("rust", args.rust),
                  ("wait", args.rust), ("mapped_batch_wait", args.batch)]
        if args.inplace_batch:
            owners.append(("inplace_batch_wait", args.batch))
        if args.drain:
            owners.append(("mapped_batch_drain", args.batch))
        identity = not args.fixed_headers
        if identity:
            owners.append(("batch_wait", args.batch))
        rates = (80_000, 350_000)
    for sample in range(REPEATS):
        for size in SIZES:
            for direction in ("outbound", "inbound"):
                for rate in rates:
                    for backend, binary in owners[::1 if sample % 2 == 0 else -1]:
                        result = measure(binary, backend, cpus, direction, size, rate, identity, args.native_driver)
                        writer.writerow([sample, backend, direction, size, rate, *result])
                        sys.stdout.flush()


if __name__ == "__main__":
    main()
