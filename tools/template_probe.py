#!/usr/bin/env python3
"""Measure repeat allocation growth of offline template operations."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from primitive_allocation import LONG, SHORT, observe

ROOT = Path(__file__).resolve().parents[1]
CASES = [(operation, size) for operation in ("validate", "compile", "render")
         for size in (64, 1500)]


def measure(executable, out):
    logs = (out / "template-allocations").resolve()
    logs.mkdir(parents=True, exist_ok=True)
    results = []
    for case in CASES:
        short = observe(executable, "rust-template", case, SHORT, logs)
        long = observe(executable, "rust-template", case, LONG, logs)
        delta = {key: long[key] - short[key] for key in ("allocations", "frees", "bytes")}
        expected = case[1] + (171 if case[0] == "render" else 0)
        passed = (delta == {"allocations": 0, "frees": 0, "bytes": 0}
                  and short["checksum"] == expected
                  and long["checksum"] == expected * 1000)
        results.append(dict(operation=case[0], size=case[1], short=short, long=long,
                            delta=delta, passed=passed))
        print(f"template {case[0]} {case[1]}B: {delta}; {'PASS' if passed else 'FAIL'}")
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    version = subprocess.check_output(["valgrind", "--version"], text=True).strip()
    control = json.loads((args.out / "allocation-report.json").read_text(encoding="utf-8"))
    positive = [row for row in control["results"] if row["control"]]
    if (control["tool"] != version or len(positive) != 2 or control["failures"]
            or not all(row["passed"] for row in positive)):
        raise SystemExit("Require successful same-version primitive allocation controls")
    with tempfile.TemporaryDirectory() as temporary:
        subprocess.run(["cargo", "+1.100.1", "build", "--release", "--locked",
                        "--example", "template_probe", "--target-dir", temporary],
                       cwd=ROOT, timeout=180, check=True)
        executable = Path(temporary) / "release/examples/template_probe"
        results = measure(executable, args.out)
    report = dict(tool=version, scope="synthetic static templates; whole-process heap deltas",
                  short_iterations=1, long_iterations=1000, results=results)
    (args.out / "template-allocation-report.json").write_text(
        json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if not all(row["passed"] for row in results):
        raise SystemExit("Template allocation evidence failed")
    print("Template observer: 6/6 zero-growth comparisons passed")


if __name__ == "__main__":
    main()
