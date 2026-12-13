#!/usr/bin/env python3
"""Compare bounded syntax admission against the pinned C parser."""
import argparse
import csv
from pathlib import Path
import subprocess
import tempfile

from check_profile_validation import ROOT, REFERENCE, SOURCES


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    with (ROOT / "tests/fixtures/cps_admission.tsv").open(newline="", encoding="utf-8") as stream:
        rows = list(csv.reader(stream, delimiter="\t"))
    if rows.pop(0) != ["id", "input", "c_expected", "rust_expected"]:
        raise SystemExit("Unexpected fixture schema")
    if len(rows) != 53 or len({row[0] for row in rows}) != len(rows):
        raise SystemExit("Unexpected case count or duplicate ID")
    for row in rows:
        if len(row) != 4 or any(c in row[1] for c in "\r\n\t\0") or len(row[1].encode()) > 8192:
            raise SystemExit("Invalid fixture row")
    stdin = "".join(row[1] + "\n" for row in rows)
    with tempfile.TemporaryDirectory() as temporary:
        exe = Path(temporary) / "cps-reference"
        source = reference / "src"
        subprocess.run(
            ["cc", "-std=c11", "-D_GNU_SOURCE", "-Wall", "-Wextra", "-Werror",
             "-I", str(source), str(ROOT / "tests/reference/cps_admission.c"),
             *(str(source / f"{name}.c") for name in SOURCES), "-o", str(exe)],
            check=True, timeout=60,
        )
        result = subprocess.run(
            [str(exe)], input=stdin, text=True, capture_output=True, check=True, timeout=10,
        ).stdout.splitlines()
    if len(result) != len(rows):
        raise SystemExit("Reference returned an unexpected number of decisions")
    for row, actual in zip(rows, result):
        if actual != row[2]:
            raise SystemExit(f"{row[0]}: C expected {row[2]}, got {actual}")
    differences = sum(row[2] != row[3] for row in rows)
    print(f"C reference {sha}: {len(rows)} template cases confirmed; "
          f"{differences} documented stricter Rust decisions")


if __name__ == "__main__":
    main()
