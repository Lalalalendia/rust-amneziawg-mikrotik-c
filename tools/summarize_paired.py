#!/usr/bin/env python3
"""Check all pairings and summarize one raw paired-udp workflow CSV."""
import csv
from pathlib import Path
from statistics import median
import sys


def summarize(path):
    with path.open(encoding="utf-8", newline="") as stream:
        samples = list(csv.DictReader(stream))
    expected = [(n, size, name) for n in range(6) for size in (64, 512, 1400)
                for name in (("c", "rust") if n % 2 == 0 else ("rust", "c"))]
    observed = [(int(r["sample"]), int(r["bytes"]), r["backend"]) for r in samples]
    if observed != expected:
        raise ValueError("Missing or out-of-order pair")
    for row in samples:
        elapsed = int(row["elapsed_ns"])
        if int(row["verified"]) != 4096 or elapsed <= 0:
            raise ValueError("Incomplete measurement")
        if int(row["combined_pps"]) != 4096 * 10**9 // elapsed:
            raise ValueError("Inconsistent rate")
        if not 0 < int(row["round_p50_ns"]) <= int(row["round_p95_ns"]) <= int(row["round_p99_ns"]):
            raise ValueError("Invalid percentile order")
    for size in ("64", "512", "1400"):
        for owner in ("c", "rust"):
            group = [r for r in samples if r["bytes"] == size and r["backend"] == owner]
            keys = ("combined_pps", "round_p50_ns", "round_p95_ns", "round_p99_ns",
                    "owner_ticks", "rss_kib")
            metrics = [median(int(r[key]) for r in group) for key in keys]
            rates = [int(r["combined_pps"]) for r in group]
            values = [owner, size, *metrics, min(rates), max(rates)]
            yield "| " + " | ".join(str(x).removesuffix(".0") for x in values) + " |"


if __name__ == "__main__":
    print("\n".join(summarize(Path(sys.argv[1]))))
