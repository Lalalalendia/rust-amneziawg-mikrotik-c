#!/usr/bin/env python3
"""Check shared profile-validation fixtures against the pinned C reference."""
import argparse
import csv
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "299ed4f8fea83c85a96f3096c50a36eda74a0e95"
SOURCES = ("transform", "blake2s", "chacha20", "cps", "fastrand", "base64", "log")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    with (ROOT / "tests/fixtures/profile_validation.tsv").open(newline="") as stream:
        rows = list(csv.reader(stream, delimiter="\t"))[1:]
    if not rows or len({row[0] for row in rows}) != len(rows):
        raise SystemExit("Empty or duplicate fixture cases")
    for row in rows:
        if len(row) != 19 or any(value not in ("0", "1") for value in row[-2:]):
            raise SystemExit("Invalid fixture row")
    stdin = "".join(" ".join(str(int(value)) for value in row[1:17]) + "\n" for row in rows)
    with tempfile.TemporaryDirectory() as temporary:
        exe = Path(temporary) / "profile-reference"
        source = reference / "src"
        subprocess.run(
            ["cc", "-std=c11", "-D_GNU_SOURCE", "-Wall", "-Wextra", "-Werror",
             "-I", str(source), str(ROOT / "tests/reference/profile_validation.c"),
             *(str(source / f"{name}.c") for name in SOURCES), "-o", str(exe)],
            check=True, timeout=60,
        )
        result = subprocess.run(
            [str(exe)], input=stdin, text=True, capture_output=True, check=True, timeout=10,
        ).stdout.splitlines()
    if len(result) != len(rows):
        raise SystemExit("Reference returned an unexpected number of decisions")
    for row, actual in zip(rows, result):
        if actual != row[17]:
            raise SystemExit(f"{row[0]}: C expected {row[17]}, got {actual}")
    divergences = sum(row[17] != row[18] for row in rows)
    print(f"C reference {sha}: {len(rows)} decisions confirmed; "
          f"{divergences} documented stricter Rust decisions")


if __name__ == "__main__":
    main()
