#!/usr/bin/env python3
"""Compare endpoint and synthetic public-key parsing to the pinned C source."""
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
    with (ROOT / "tests/fixtures/config_inputs.tsv").open(newline="") as stream:
        rows = list(csv.reader(stream, delimiter="\t"))
    if rows.pop(0) != ["id", "kind", "input", "c_expected", "rust_expected"]:
        raise SystemExit("Unexpected fixture schema")
    if len(rows) != 54 or len({row[0] for row in rows}) != len(rows):
        raise SystemExit("Unexpected case count or duplicate ID")
    for row in rows:
        if len(row) != 5 or row[1] not in ("L", "R", "K"):
            raise SystemExit("Invalid fixture row")
        if any(c in row[2] for c in "\r\n\t") or len(row[2].encode()) > 4090:
            raise SystemExit("Invalid fixture input")
    stdin = "".join(f"{row[1]}\t{row[2]}\n" for row in rows)
    with tempfile.TemporaryDirectory() as temporary:
        exe = Path(temporary) / "config-input-reference"
        source = reference / "src"
        subprocess.run(
            ["cc", "-std=c11", "-D_GNU_SOURCE", "-Wall", "-Wextra", "-Werror",
             "-I", str(source), str(ROOT / "tests/reference/config_inputs.c"),
             str(source / "proxy.c"), *(str(source / f"{name}.c") for name in SOURCES),
             "-pthread", "-o", str(exe)],
            check=True, timeout=60,
        )
        result = subprocess.run(
            [str(exe)], input=stdin, text=True, capture_output=True, check=True, timeout=10,
        ).stdout.splitlines()
    if len(result) != len(rows):
        raise SystemExit("Reference returned an unexpected number of decisions")
    for row, actual in zip(rows, result):
        if actual != row[3]:
            raise SystemExit(f"{row[0]}: C expected {row[3]}, got {actual}")
    differences = sum(row[3] != row[4] for row in rows)
    print(f"C reference {sha}: {len(rows)} input cases confirmed; "
          f"{differences} documented Rust differences")


if __name__ == "__main__":
    main()
