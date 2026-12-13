#!/usr/bin/env python3
"""Check native type/length predicate fixtures with pinned reference constants."""
import argparse
import csv
from pathlib import Path
import subprocess
import tempfile

from check_profile_validation import ROOT, REFERENCE


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    with (ROOT / "tests/fixtures/native_message_shapes.tsv").open(newline="", encoding="utf-8") as file:
        rows = list(csv.reader(file, delimiter="\t"))
    if rows.pop(0) != ["id", "type_word", "length", "caller_limit", "c_shape", "rust_decision"]:
        raise SystemExit("Unexpected native shape schema")
    if len(rows) != 43 or len({row[0] for row in rows}) != len(rows):
        raise SystemExit("Unexpected case count or duplicate ID")
    for row in rows:
        if len(row) != 6 or not 0 <= int(row[1]) <= 4294967295:
            raise SystemExit("Invalid shape row")
        if not 0 <= int(row[2]) <= 1501 or not 0 <= int(row[3]) <= 1501:
            raise SystemExit("Invalid synthetic length or bound")
    stdin = "".join(f"{row[1]} {row[2]}\n" for row in rows)
    with tempfile.TemporaryDirectory() as temporary:
        exe = Path(temporary) / "native-shape-reference"
        subprocess.run(
            ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
             "-I", str(reference / "src"), str(ROOT / "tests/reference/native_message_shapes.c"),
             "-o", str(exe)], check=True, timeout=30,
        )
        actual = subprocess.run(
            [str(exe)], input=stdin, text=True, capture_output=True, check=True, timeout=10,
        ).stdout.splitlines()
    if actual != [row[4] for row in rows]:
        raise SystemExit("Native reference shape fixture differs")
    print(f"C reference {sha}: {len(rows)} native shape projections confirmed")


if __name__ == "__main__":
    main()
