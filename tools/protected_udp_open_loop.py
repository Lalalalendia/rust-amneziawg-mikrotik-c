#!/usr/bin/env python3
"""Frozen-C-verified protected-profile load, strictly synthetic localhost."""
import argparse
import csv
import os
from pathlib import Path
import select
import subprocess
import sys
import time
from contextlib import closing

from native_udp_driver import run_native
import gso_report
import gso_calibration
import gro_report
from packet_flow_open_loop import COLUMNS, collect, frame, payload
from paired_udp import initiation, peer, profile, usage

PROFILES = ("fixed_pad", "fixed_hp", "range_hp")
SIZES = (64, 1400)
RATES = (80_000, 350_000)


def params_for(name, front, remote):
    params = profile(front, remote)
    params.pop("AWG_NO_GRO")
    params["AWG_JMIN"] = "2"
    for i in range(1, 5):
        low = 100 * i
        params[f"AWG_S{i}"] = "16"
        params[f"AWG_H{i}"] = f"{low}-{low + 31}" if name == "range_hp" else str(low)
    if name != "fixed_pad":
        params["AWG_HEADER_PROTECTION_KEY"] = "33" * 32
    return params


def decode(helper, operation, wire):
    return subprocess.run(
        [str(helper.resolve()), operation], input=wire, stdout=subprocess.PIPE,
        check=True, timeout=3,
    ).stdout


def startup(proc, client, server, front, helper):
    native = initiation(1)
    server.settimeout(0.1)
    for _ in range(20):
        if proc.poll() is not None:
            raise RuntimeError("owner exited during startup")
        client.sendto(native, front)
        try:
            wire, remote = server.recvfrom(1501)
        except TimeoutError:
            continue
        if remote[0] != "127.0.0.1" or decode(helper, "decode-startup", wire) != native:
            raise ValueError("unexpected startup datagram")
        server.settimeout(1)
        deadline = time.monotonic() + 0.05
        while time.monotonic() < deadline:
            readable, _, _ = select.select([server], [], [], max(0, deadline - time.monotonic()))
            if not readable:
                break
            wire, source = server.recvfrom(1501)
            if source != remote or decode(helper, "decode-startup", wire) != native:
                raise ValueError("unexpected startup traffic")
        return remote
    raise TimeoutError("protected startup")


def prime(client, server, front, remote, helper, body):
    native = frame(4, 0, body)
    client.sendto(native, front)
    wire, source = server.recvfrom(1501)
    if source != remote or decode(helper, "decode-transport", wire) != native:
        raise ValueError("unexpected outbound transport")
    server.sendto(wire, remote)
    reply, source = client.recvfrom(1501)
    if source != front or reply != native:
        raise ValueError("unexpected inbound transport")


def measure(name, backend, binary, helper, cpus, direction, size, rate, report=None, gro_stats=None, source_gso=False):
    with closing(peer()) as client, closing(peer()) as server:
        with closing(peer()) as reservation:
            front = reservation.getsockname()
        params = params_for(name, front, server.getsockname())
        cmd = ["taskset", "-c", str(cpus[1]), str(binary.resolve())]
        if backend == "wait":
            params["AWG_TEST_WAIT"] = "1"
        if backend in ("mapped_batch_wait", "mapped_batch_drain", "baseline_mapped_batch_wait"):
            params["AWG_TEST_BATCH_MAP"] = "1"
        if backend == "mapped_batch_drain":
            params["AWG_TEST_BATCH_DRAIN"] = "1"
        if backend.startswith("depth_"):
            params["AWG_TEST_BATCH_MAP"] = "1"
            params["AWG_TEST_BATCH_DEPTH"] = backend.removeprefix("depth_")
        c_owner = backend in ("c", "c_gso", "c_plain", "c_gro")
        rx_test = backend.startswith(("recvmsg_", "gro_"))
        instrumented = rx_test or backend.startswith(("gso_", "plain_"))
        enabled = backend.startswith("gso_")
        depth = 0
        if backend in ("c_gso", "c_plain", "c_gro"):
            params["AWG_NO_GRO"] = "0" if backend == "c_gro" else "1"
            params["AWG_NO_GSO"] = "0" if backend == "c_gso" else "1"
        if instrumented:
            depth = int(backend.rsplit("_", 1)[1])
            params["AWG_TEST_BATCH_MAP"] = "1"
            params["AWG_TEST_BATCH_DEPTH"] = str(depth)
            params["AWG_TEST_BATCH_REPORT"] = "1"
            if enabled:
                params["AWG_TEST_BATCH_GSO"] = "1"
            if rx_test:
                params["AWG_TEST_BATCH_GRO"] = "1" if backend.startswith("gro_") else "0"
        if not c_owner:
            cmd.extend(str(a[1]) for a in (front, client.getsockname(), server.getsockname()))
        proc = subprocess.Popen(
            cmd, env=params,
            stdin=subprocess.PIPE if instrumented else subprocess.DEVNULL,
            stdout=subprocess.PIPE if instrumented else subprocess.DEVNULL,
        )
        try:
            remote = startup(proc, client, server, front, helper)
            body = payload(size)
            prime(client, server, front, remote, helper, body)
            if direction == "outbound":
                result = collect(proc, client, server, front, remote, (4, 400),
                                 body, rate, cpus[2], helper, source_gso=source_gso)
            else:
                result = collect(proc, server, client, remote, front, (400, 4),
                                 body, rate, cpus[2], helper)
            if instrumented:
                if report is None:
                    raise RuntimeError("missing offload report destination")
                path, sample = report
                key = (sample, backend, direction, size, rate)
                if rx_test:
                    if gro_stats is None:
                        raise RuntimeError("missing GRO report destination")
                    stats, rx_stats = gro_report.finish(proc, backend.startswith("gro_"), depth)
                    gro_report.append(gro_stats, key, rx_stats)
                else:
                    stats = gso_report.finish(proc, enabled, depth)
                gso_report.append(path, key, stats)
            return result
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=3)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise


def direct(helper, cpus, size, rate, duration, source_gso=False):
    with closing(peer()) as sender, closing(peer()) as receiver:
        result = run_native(
            helper, sender, receiver, receiver.getsockname(), sender.getsockname(),
            (400, 400), size, rate, duration, cpus[0], cpus[2], os.getpid(),
            lambda _: (0, 0), source_gso=source_gso,
        )
        sent, attempted, elapsed, tx, seen, tail, rx, *_ = result
        accepted, received = sum(sent), sum(seen)
        planned = rate * duration
        assert 0 < received <= accepted <= attempted <= planned
        assert not any(b and not a for a, b in zip(sent, seen, strict=True))
        assert elapsed > 0 and tail <= received
        return [size, rate, planned, attempted, accepted, received,
                accepted - received, planned - attempted, elapsed, tx, rx, tail]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--batch", type=Path, required=True)
    parser.add_argument("--helper", type=Path, required=True)
    parser.add_argument("--baseline-batch", type=Path, help="previous Rust mapped batch binary")
    parser.add_argument("--profile", choices=PROFILES, required=True)
    parser.add_argument("--calibration", type=Path, required=True)
    parser.add_argument("--drain", action="store_true", help="include bounded direction drain")
    parser.add_argument("--depth-sweep", action="store_true", help="compare mapped batch depths")
    parser.add_argument("--gso-sweep", action="store_true", help="compare GSO on/off")
    parser.add_argument("--offload-stats", type=Path, help="whole-owner counters CSV")
    parser.add_argument("--rate-plan", type=Path, help="frozen calibrated GSO targets")
    parser.add_argument("--gro-sweep", action="store_true", help="compare GRO receive only")
    parser.add_argument("--gro-stats", type=Path, help="GRO receive counters CSV")
    parser.add_argument("--source-gso", action="store_true", help="positive eight-segment source for GRO")
    args = parser.parse_args()
    if args.source_gso and not args.gro_sweep:
        parser.error("--source-gso requires --gro-sweep")
    offload = args.gso_sweep or args.gro_sweep
    if args.gso_sweep and args.gro_sweep:
        parser.error("GSO and GRO sweeps are separate")
    if args.gro_sweep != (args.gro_stats is not None):
        parser.error("--gro-sweep requires --gro-stats, and vice versa")
    if offload != (args.rate_plan is not None):
        parser.error("offload sweep requires --rate-plan, and vice versa")
    if offload and (args.depth_sweep or args.drain or args.baseline_batch):
        parser.error("offload sweep is a separate experiment")
    if offload != (args.offload_stats is not None):
        parser.error("offload sweep requires --offload-stats, and vice versa")
    if args.depth_sweep and (args.drain or args.baseline_batch):
        parser.error("--depth-sweep is separate from --drain and --baseline-batch")
    from packet_flow_topology import choose_cpus

    cpus = choose_cpus()
    if len(cpus) < 3:
        raise RuntimeError("three logical CPUs required")
    os.sched_setaffinity(0, {cpus[0]})
    os.environ["AWG_TEST_FIXTURE_PROFILE"] = args.profile
    print(f"profile={args.profile} sender={cpus[0]} owner={cpus[1]} receiver={cpus[2]} hz={os.sysconf('SC_CLK_TCK')}",
          file=sys.stderr)
    low = direct(args.helper, cpus, 64, 1000, 1, source_gso=args.source_gso)
    assert low[4] >= 900 and low[6] == 0
    rates = {size: RATES for size in SIZES}
    if offload:
        rates = gso_calibration.preflight(
            args.calibration, args.rate_plan, SIZES,
            lambda size, rate: direct(args.helper, cpus, size, rate, 2,
                                      source_gso=args.source_gso),
            os.sysconf("SC_CLK_TCK"),
        )
    else:
        with args.calibration.open("w", newline="") as stream:
            writer = csv.writer(stream, lineterminator="\n")
            writer.writerow(["bytes", "target_pps", "planned", "attempted", "accepted",
                             "received", "loss", "skipped_slots", "elapsed_ns",
                             "sender_cpu_ns", "receiver_cpu_ns", "tail_received"])
            for size in SIZES:
                for rate in RATES:
                    writer.writerow(direct(args.helper, cpus, size, rate, 2))
    owners = [("c", args.reference), ("wait", args.rust), ("mapped_batch_wait", args.batch)]
    if args.baseline_batch:
        owners.insert(2, ("baseline_mapped_batch_wait", args.baseline_batch))
    if args.drain:
        owners.append(("mapped_batch_drain", args.batch))
    repeats = 2
    if args.depth_sweep:
        owners = [("c", args.reference), ("wait", args.rust)]
        owners.extend((f"depth_{depth}", args.batch) for depth in (1, 4, 8, 16, 32))
        repeats = 3
    if args.gso_sweep:
        owners = [("c_plain", args.reference), ("c_gso", args.reference)]
        for depth in (8, 16):
            owners.extend(((f"plain_{depth}", args.batch), (f"gso_{depth}", args.batch)))
        repeats = 3
    if args.gro_sweep:
        owners = [("c_plain", args.reference), ("c_gro", args.reference),
                  ("plain_8", args.batch), ("recvmsg_8", args.batch), ("gro_8", args.batch)]
        repeats = 3
        with args.gro_stats.open("w", newline="") as stream:
            csv.writer(stream, lineterminator="\n").writerow(
                ["sample", "backend", "load_direction", "bytes", "target_pps", *gro_report.FIELDS])
    if offload:
        with args.offload_stats.open("w", newline="") as stream:
            csv.writer(stream, lineterminator="\n").writerow(
                ["sample", "backend", "load_direction", "bytes", "target_pps", *gso_report.FIELDS])
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(COLUMNS)
    for sample in range(repeats):
        for size in SIZES:
            for direction in ("outbound", "inbound"):
                for rate in rates[size]:
                    for backend, binary in owners[::1 if sample % 2 == 0 else -1]:
                        result = measure(args.profile, backend, binary, args.helper,
                                         cpus, direction, size, rate,
                                         (args.offload_stats, sample) if offload else None,
                                         args.gro_stats, args.source_gso)
                        writer.writerow([sample, backend, direction, size, rate, *result])
                        sys.stdout.flush()
    if offload:
        gso_calibration.postflight(
            args.calibration, rates,
            lambda size, rate: direct(args.helper, cpus, size, rate, 2,
                                      source_gso=args.source_gso),
        )


if __name__ == "__main__":
    main()
