#!/usr/bin/env python3
"""Verify the frozen primitive test inventory. Not a Rust parity claim."""
import argparse
import csv
from pathlib import Path
import subprocess

from check_profile_validation import ROOT, REFERENCE
from reference_test_manifest import named_tests, read_tsv, verify_coverage

GROUPS = {
    "base64": "M03B1",
    "blake2s": "M03B1",
    "chacha20": "M03B2",
    "cps": "M03B3",
}


def inventory(reference):
    expected = []
    for group, stage in GROUPS.items():
        path = f"src/test_{group}.c"
        source = (reference / path).read_text(encoding="utf-8")
        executed = named_tests(source, path)
        expected.extend((group, path, name, stage) for name in executed)
    return expected


def check_coverage(expected):
    rows = read_tsv(
        ROOT / "docs/crypto-test-coverage.tsv",
        ["c_test", "coverage", "rust_test", "boundary"],
    )
    counts = verify_coverage(rows, [row[2] for row in expected])
    print("Primitive coverage inventory: " + ", ".join(
        f"{counts[key]} {key}" for key in ("mapped", "partial", "deferred")))
    return counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    with (ROOT / "docs/crypto-test-inventory.tsv").open(newline="", encoding="utf-8") as stream:
        reader = csv.reader(stream, delimiter="\t")
        if next(reader) != ["group", "c_source", "c_test", "planned_stage", "status"]:
            raise SystemExit("Unexpected inventory schema")
        rows = list(reader)
    if any(len(row) != 5 or row[4] != "reference-only" for row in rows):
        raise SystemExit("Unexpected inventory status; migration evidence must be reviewed")
    expected = inventory(reference)
    if [tuple(row[:4]) for row in rows] != expected:
        raise SystemExit("Primitive test inventory differs from pinned C source")
    print(f"C reference {sha}: {len(rows)} named tests inventoried in {len(GROUPS)} groups")
    check_coverage(expected)


if __name__ == "__main__":
    main()
