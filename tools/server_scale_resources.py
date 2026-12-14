#!/usr/bin/env python3
"""Measure a paced, verified UDP fixture in isolated Linux test processes.

The reported CPU/RSS include the fixture and all peers, not just ServerCore.
The timed round loop is not independent offered load or a throughput ceiling.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import re
import subprocess
import tempfile

TOOLCHAIN = "1.100.1"
COUNTS = (16, 64, 128, 256)
ROUNDS = 128
REPEATS = 3
PREFIX = "runtime::server::tests::udp::scale::resource_"
MARKER = re.compile(
    r"AWG_SCALE_SAMPLE_V1 peers=(\d+) rounds=(\d+) "
    r"datagrams=(\d+) elapsed_ns=(\d+)"
)


def sample_counts(stdout, count):
    matches = [
        MARKER.fullmatch(line)
        for line in stdout.splitlines()
        if line.startswith("AWG_SCALE_SAMPLE_V1")
    ]
    if len(matches) != 1 or matches[0] is None:
        raise ValueError("expected exactly one complete scale sample")
    peers, rounds, datagrams, elapsed_ns = map(int, matches[0].groups())
    if (peers, rounds, datagrams) != (count, ROUNDS, 2 * count * ROUNDS):
        raise ValueError("scale sample did not cover the expected matrix")
    if elapsed_ns <= 0:
        raise ValueError("nonpositive timed round interval")
    return {
        "peers": peers,
        "rounds": rounds,
        "verified_datagrams": datagrams,
        "round_interval_ns": elapsed_ns,
        "paced_verified_pps": datagrams * 1_000_000_000 / elapsed_ns,
    }


def process_usage(text):
    fields = text.strip().split("\t")
    if len(fields) != 4:
        raise ValueError("unexpected GNU time output")
    wall, user, system = map(float, fields[:3])
    rss = int(fields[3])
    if not all(math.isfinite(n) and n >= 0 for n in (wall, user, system)) or rss <= 0:
        raise ValueError("invalid process resource sample")
    # GNU time uses centisecond resolution; a very short sample can be zero.
    return {
        "process_wall_seconds": wall,
        "process_user_seconds": user,
        "process_system_seconds": system,
        "process_peak_rss_kib": rss,
    }


def command(*args):
    return subprocess.check_output(args, text=True, timeout=120).strip()


def build():
    result = subprocess.run(
        [
            "cargo", f"+{TOOLCHAIN}", "test", "--release", "--locked",
            "--lib", "--no-run", "--message-format=json",
        ],
        stdout=subprocess.PIPE,
        text=True,
        check=True,
        timeout=600,
    )
    binaries = set()
    for line in result.stdout.splitlines():
        item = json.loads(line)
        if (
            item.get("reason") == "compiler-artifact"
            and item.get("target", {}).get("name") == "awg_proxy_rust"
            and item.get("target", {}).get("kind") == ["lib"]
            and item.get("profile", {}).get("test")
            and item.get("executable")
        ):
            binaries.add(Path(item["executable"]).resolve())
    if len(binaries) != 1:
        raise ValueError("expected one release library test executable")
    binary = binaries.pop()
    listed = command(str(binary), "--list", "--ignored")
    for count in COUNTS:
        if f"{PREFIX}{count}_clients: test" not in listed.splitlines():
            raise ValueError(f"missing isolated scale test for {count} peers")
    return binary


def measure(binary, count, repeat):
    with tempfile.TemporaryDirectory() as directory:
        timing = Path(directory) / "time.tsv"
        result = subprocess.run(
            [
                "/usr/bin/time", "-f", "%e\t%U\t%S\t%M", "-o", str(timing),
                str(binary), "--ignored", "--exact", f"{PREFIX}{count}_clients",
                "--nocapture", "--test-threads=1",
            ],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env={**os.environ, "LC_ALL": "C"},
            timeout=120,
        )
        if result.returncode:
            raise RuntimeError(
                f"scale test failed ({count}, {repeat}):\n{result.stdout}\n{result.stderr}"
            )
        if "1 passed; 0 failed;" not in result.stdout:
            raise ValueError("exactly one successful test was required")
        row = sample_counts(result.stdout, count)
        row.update(process_usage(timing.read_text()))
        row["repeat"] = repeat
        return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Linux":
        raise RuntimeError("Linux GNU time is required")
    if not Path("/usr/bin/time").is_file():
        raise RuntimeError("GNU time must be installed at /usr/bin/time")
    binary = build()
    metadata = {
        "schema": "awg-paced-server-resource-v1",
        "scope": "whole-test-process; synthetic closed-loop UDP",
        "revision": command("git", "rev-parse", "HEAD"),
        "lock_sha256": hashlib.sha256(Path("Cargo.lock").read_bytes()).hexdigest(),
        "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
        "compiler": command("rustc", f"+{TOOLCHAIN}", "-Vv"),
        "host": command("uname", "-smr"),
        "cpu": command("lscpu"),
        "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "time_tool": command("/usr/bin/time", "--version"),
        "queue_slots_per_direction": 16,
        "native_datagram_bytes": 48,
        "samples": [],
    }
    # Rotate sizes between repetitions, retaining every raw measurement.
    for repeat in range(REPEATS):
        order = COUNTS[repeat:] + COUNTS[:repeat]
        for count in order:
            row = measure(binary, count, repeat)
            metadata["samples"].append(row)
            print(json.dumps(row, sort_keys=True), flush=True)
    expected = {(count, repeat) for count in COUNTS for repeat in range(REPEATS)}
    actual = {(row["peers"], row["repeat"]) for row in metadata["samples"]}
    if actual != expected or len(metadata["samples"]) != len(expected):
        raise ValueError("incomplete or duplicate measurement matrix")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(metadata, indent=2, allow_nan=False) + "\n")


if __name__ == "__main__":
    main()
