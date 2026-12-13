#!/usr/bin/env python3
"""Paired Linux loopback measurements for a single synthetic profile."""
import argparse
import base64
import csv
import hashlib
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import time
from contextlib import closing

HOST = "127.0.0.1"
ROUNDS = 2048
SERVER = bytes([17]) * 32
CLIENT = bytes([34]) * 32


def peer():
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind((HOST, 0))
    sock.settimeout(1)
    return sock


def profile(front, server):
    return dict(AWG_MODE="normal", AWG_LISTEN=f"{HOST}:{front[1]}",
                AWG_REMOTE=f"{HOST}:{server[1]}", AWG_JC="0", AWG_JMIN="1",
                AWG_JMAX="8", AWG_S1="0", AWG_S2="0", AWG_S3="0", AWG_S4="0",
                AWG_H1="100", AWG_H2="200", AWG_H3="300", AWG_H4="400",
                AWG_SERVER_PUB=base64.b64encode(SERVER).decode(),
                AWG_CLIENT_PUB=base64.b64encode(CLIENT).decode(),
                AWG_AUTO_CPU="off", AWG_NO_GRO="1", AWG_STATE_FILE="",
                AWG_LOG_LEVEL="error")


def initiation(word):
    prefix = struct.pack("<II", word, 1) + bytes(108)
    key = hashlib.blake2s(b"mac1----" + SERVER).digest()
    return prefix + hashlib.blake2s(prefix, key=key, digest_size=16).digest() + bytes(16)


def ready(process, client, server, front):
    client.settimeout(1)
    server.settimeout(0.1)
    for _ in range(20):
        if process.poll() is not None:
            raise RuntimeError(f"owner exited during startup ({process.returncode})")
        client.sendto(initiation(1), front)
        try:
            wire, remote = server.recvfrom(1501)
        except TimeoutError:
            continue
        if wire != initiation(100) or remote[0] != HOST:
            raise ValueError("unexpected startup datagram")
        server.settimeout(1)
        return remote
    raise TimeoutError("owner startup")


def exchange(client, server, front, remote, native, expected):
    client.sendto(native, front)
    wire, source = server.recvfrom(1501)
    if source != remote or wire != expected:
        raise ValueError("unexpected outbound datagram")
    server.sendto(wire, remote)
    reply, source = client.recvfrom(1501)
    if source != front or reply != native:
        raise ValueError("unexpected inbound datagram")


def usage(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().split(") ", 1)[1].split()
    rss = int(fields[21]) * os.sysconf("SC_PAGE_SIZE") // 1024
    return int(fields[11]) + int(fields[12]), rss


def measure(binary, backend, cpu, size):
    with closing(peer()) as client, closing(peer()) as server:
        with closing(peer()) as reservation:
            front = reservation.getsockname()
        params = profile(front, server.getsockname())
        cmd = ["taskset", "-c", str(cpu), str(binary.resolve())]
        if backend == "rust":
            cmd.extend(str(a[1]) for a in (front, client.getsockname(), server.getsockname()))
        proc = subprocess.Popen(cmd, env=params, stdin=subprocess.DEVNULL,
                                stdout=subprocess.DEVNULL)
        try:
            remote = ready(proc, client, server, front)
            payload = bytes([0x59]) * (size - 16)
            samples = []
            for counter in range(128 + ROUNDS):
                native = struct.pack("<IIQ", 4, 1, counter) + payload
                expected = struct.pack("<I", 400) + native[4:]
                if counter == 128:
                    ticks, _ = usage(proc.pid)
                    started = time.perf_counter_ns()
                before = time.perf_counter_ns()
                exchange(client, server, front, remote, native, expected)
                if counter >= 128:
                    samples.append(time.perf_counter_ns() - before)
            elapsed = time.perf_counter_ns() - started
            after, rss = usage(proc.pid)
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
    samples.sort()
    percentiles = [samples[(ROUNDS * p + 99) // 100 - 1] for p in (50, 95, 99)]
    return [2 * ROUNDS, elapsed, 2 * ROUNDS * 10**9 // elapsed, *percentiles, after - ticks, rss]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    args = parser.parse_args()
    cpus = sorted(os.sched_getaffinity(0))
    if len(cpus) < 2:
        raise RuntimeError("two logical CPUs required")
    os.sched_setaffinity(0, {cpus[0]})
    print(f"driver={cpus[0]} owner={cpus[1]} hz={os.sysconf('SC_CLK_TCK')}", file=sys.stderr)
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(["sample", "backend", "bytes", "verified", "elapsed_ns", "combined_pps",
                     "round_p50_ns", "round_p95_ns", "round_p99_ns", "owner_ticks", "rss_kib"])
    owners = [("c", args.reference), ("rust", args.rust)]
    for sample in range(6):
        for size in (64, 512, 1400):
            for name, binary in owners[::1 if sample % 2 == 0 else -1]:
                writer.writerow([sample, name, size, *measure(binary, name, cpus[1], size)])


if __name__ == "__main__":
    main()
