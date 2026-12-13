#!/usr/bin/env python3
"""Paired offline microbenchmarks; comparative evidence, not a router claim."""
import argparse
import csv
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile

from primitive_allocation import measure_allocations

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "299ed4f8fea83c85a96f3096c50a36eda74a0e95"
SAMPLES = 5
ITERATIONS = 10000
CASES = [(op, size) for op in ("hash", "mac", "stream") for size in (64, 1024, 4096)]
CFLAGS = ["-O2", "-Wall", "-Wextra", "-Werror", "-std=c11", "-D_GNU_SOURCE",
          "-flto", "-ffunction-sections", "-fdata-sections", "-Wl,--gc-sections"]


def run(args, cwd=ROOT, timeout=120):
    return subprocess.check_output(args, cwd=cwd, text=True, timeout=timeout).strip()


def parse(output):
    rows = {}
    for line in output.splitlines():
        operation, length, iterations, elapsed, checksum = line.split("\t")
        case = (operation, int(length))
        values = (int(iterations), int(elapsed), int(checksum))
        if case in rows or values[0] != ITERATIONS or values[1] <= 0 or values[2] < 0:
            raise ValueError(f"Invalid measurement: {case}")
        rows[case] = values
    if set(rows) != set(CASES):
        raise ValueError("Missing or unexpected benchmark cases")
    return rows


def compare(pair):
    for case in CASES:
        if pair["c"][case][2] != pair["rust"][case][2]:
            raise ValueError(f"Reference checksum differs: {case}")


def measure(executables):
    baseline = {lang: parse(run([str(executable)])) for lang, executable in executables.items()}
    compare(baseline)
    rows = []
    for sample in range(SAMPLES):
        order = ["c", "rust"] if sample % 2 == 0 else ["rust", "c"]
        pair = {lang: parse(run([str(executables[lang])])) for lang in order}
        compare(pair)
        for lang in order:
            for case in CASES:
                iterations, elapsed, checksum = pair[lang][case]
                if checksum != baseline[lang][case][2]:
                    raise ValueError(f"Unstable checksum: {lang} {case}")
                rows.append(dict(language=lang, operation=case[0], size=case[1],
                                 sample=sample + 1, iterations=iterations,
                                 elapsed_ns=elapsed, checksum=checksum))
    return rows


def summarize(rows):
    summaries = []
    for operation, size in CASES:
        values = {}
        for lang in ("c", "rust"):
            ns = [row["elapsed_ns"] / row["iterations"] for row in rows
                  if (row["language"], row["operation"], row["size"]) ==
                  (lang, operation, size)]
            if len(ns) != SAMPLES:
                raise ValueError("Incomplete paired samples")
            values[lang] = dict(median_ns=statistics.median(ns), min_ns=min(ns), max_ns=max(ns))
        summaries.append(dict(operation=operation, size=size, **values,
                              rust_over_c=values["rust"]["median_ns"] / values["c"]["median_ns"]))
    return summaries


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--allocations", action="store_true")
    args = parser.parse_args()
    reference = args.reference.resolve()
    revision = run(["git", "rev-parse", "HEAD"], cwd=reference)
    if revision != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {revision}")
    source = reference / "src"
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temporary:
        temp = Path(temporary)
        c_executable = temp / "c-probe"
        subprocess.run(["cc", *CFLAGS, "-I", str(source),
                        str(ROOT / "tests/reference/primitive_probe.c"),
                        str(source / "blake2s.c"), str(source / "chacha20.c"),
                        "-o", str(c_executable)], check=True, timeout=120)
        subprocess.run(["cargo", "+1.100.1", "build", "--release", "--locked",
                        "--example", "primitive_probe", "--target-dir", str(temp / "target")],
                       cwd=ROOT, check=True, timeout=180)
        rust_executable = temp / "target/release/examples/primitive_probe"
        executables = {"c": c_executable, "rust": rust_executable}
        rows = measure(executables)
        if args.allocations:
            measure_allocations(executables, CASES, args.out)
    metadata = dict(reference=revision, rust_revision=run(["git", "rev-parse", "HEAD"]),
                    compiler_c=run(["cc", "--version"]), c_flags=CFLAGS,
                    compiler_rust=run(["rustc", "+1.100.1", "-Vv"]),
                    rust_profile="release (Cargo.toml: lto=true, codegen-units=1)",
                    os=platform.platform(), cpu_info=run(["lscpu"]), iterations=ITERATIONS,
                    samples=SAMPLES, warmups=1, scope="synthetic primitive calls only")
    summary = summarize(rows)
    with (args.out / "samples.csv").open("w", newline="", encoding="utf-8") as file:
        writer = csv.DictWriter(file, fieldnames=list(rows[0]))
        writer.writeheader()
        writer.writerows(rows)
    (args.out / "report.json").write_text(json.dumps(
        dict(metadata=metadata, results=summary), indent=2) + "\n", encoding="utf-8")
    print(f"{len(rows)} measurements; all {len(CASES)} paired checksums matched")
    for result in summary:
        print(f"{result['operation']} {result['size']}B: "
              f"C {result['c']['median_ns']:.1f} ns, Rust {result['rust']['median_ns']:.1f} ns, "
              f"Rust/C {result['rust_over_c']:.3f}")


if __name__ == "__main__":
    main()
