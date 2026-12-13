#!/usr/bin/env python3
"""Measure ordinary buffer operations without network or allocation instrumentation in timings."""
import argparse
import json
from pathlib import Path
import statistics
import subprocess
import tempfile

from primitive_allocation import LONG, SHORT, observe, require_positive_controls

ROOT = Path(__file__).resolve().parents[1]
CASES = [(operation, size) for operation in ("trim", "edit", "reset")
         for size in (64, 512, 1756, 4096)]
ITERATIONS = 100000
SAMPLES = 5


def expected(case):
    operation, size = case
    return size + 35 if operation == "edit" else size


def allocation_case(executable, case, logs):
    short = observe(executable, "rust-buffer", case, SHORT, logs)
    long = observe(executable, "rust-buffer", case, LONG, logs)
    delta = {key: long[key] - short[key] for key in ("allocations", "frees", "bytes")}
    value = expected(case)
    passed = (delta == {"allocations": 0, "frees": 0, "bytes": 0}
              and short["checksum"] == value and long["checksum"] == value * 1000)
    return dict(operation=case[0], size=case[1], short=short, long=long,
                delta=delta, passed=passed)


def timed(executable, case):
    operation, size = case
    output = subprocess.check_output(
        [str(executable), "--time", operation, str(size), str(ITERATIONS)],
        text=True, timeout=90,
    ).strip().split("\t")
    if len(output) != 5 or output[:3] != [operation, str(size), str(ITERATIONS)]:
        raise ValueError(f"Unexpected timing output: {case}")
    elapsed, checksum = map(int, output[3:])
    if elapsed <= 0 or checksum != expected(case) * ITERATIONS:
        raise ValueError(f"Invalid timing or checksum: {case}")
    return elapsed


def measure(executable, out):
    logs = (out / "buffer-allocations").resolve()
    logs.mkdir(parents=True, exist_ok=True)
    allocations = [allocation_case(executable, case, logs) for case in CASES]
    # Run an untimed warmup, then alternate case order between measured passes.
    for case in CASES:
        timed(executable, case)
    samples = {case: [] for case in CASES}
    for repeat in range(SAMPLES):
        order = CASES if repeat % 2 == 0 else list(reversed(CASES))
        for case in order:
            samples[case].append(timed(executable, case))
    timings = []
    for case in CASES:
        values = samples[case]
        ns = [value / ITERATIONS for value in values]
        timings.append(dict(operation=case[0], size=case[1], elapsed_ns=values,
                            median_ns=statistics.median(ns), min_ns=min(ns), max_ns=max(ns)))
    return allocations, timings


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    version = require_positive_controls(args.out)
    with tempfile.TemporaryDirectory() as temporary:
        subprocess.run(["cargo", "+1.100.1", "build", "--release", "--locked",
                        "--example", "buffer_probe", "--target-dir", temporary],
                       cwd=ROOT, timeout=180, check=True)
        executable = Path(temporary) / "release/examples/buffer_probe"
        allocations, timings = measure(executable, args.out)
    report = dict(tool=version, scope="synthetic initialized storage; no traffic",
                  short_iterations=1, long_iterations=1000, timing_iterations=ITERATIONS,
                  samples=SAMPLES, allocations=allocations, timings=timings)
    (args.out / "buffer-resource-report.json").write_text(
        json.dumps(report, indent=2) + "\n", encoding="utf-8")
    for result in allocations:
        print(f"buffer {result['operation']} {result['size']}B: {result['delta']}; "
              f"{'PASS' if result['passed'] else 'FAIL'}")
    for result in timings:
        print(f"buffer {result['operation']} {result['size']}B: "
              f"median {result['median_ns']:.1f} ns/op")
    if not all(row["passed"] for row in allocations):
        raise SystemExit("Buffer allocation evidence failed")
    print("Buffer observer: 12/12 zero-growth comparisons; 60 timing samples")


if __name__ == "__main__":
    main()
