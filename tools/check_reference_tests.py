#!/usr/bin/env python3
"""Verify every registered reference C test, independently of migration claims."""
import argparse
from pathlib import Path
import re
import subprocess

from check_profile_validation import ROOT, REFERENCE
from reference_test_manifest import named_tests, read_tsv, verify_coverage

STAGES = {
    "base64": "M03",
    "blake2s": "M03/M04",
    "chacha20": "M03",
    "cps": "M03/M04",
    "transform": "M04",
    "session": "M06",
    "dns": "M07",
    "state": "M07/M08",
    "gro": "M09",
    "gso": "M09",
    "mtu": "M04/M09",
    "perf": "M09/M14",
    "rotate": "M08",
    "stress": "M12/M15",
}


def inventory(reference):
    makefile = (reference / "Makefile").read_text(encoding="utf-8")
    match = re.search(r"^test:[ \t]+([^\n]+)$", makefile, re.MULTILINE)
    if not match:
        raise ValueError("Missing regular reference test target")
    targets = match.group(1).split()
    if len(targets) != len(set(targets)):
        raise ValueError("Duplicate reference test targets")
    regular = [target.removeprefix("test-") for target in targets]
    if targets != [f"test-{group}" for group in regular] or "stress" in regular:
        raise ValueError("Unexpected regular target layout")
    groups = [*regular, "stress"]
    sources = {path.stem.removeprefix("test_")
               for path in (reference / "src").glob("test_*.c")}
    if set(groups) != sources or sources != set(STAGES):
        raise ValueError("Reference test files and planned stages differ")
    rows = []
    for group in groups:
        source = f"src/test_{group}.c"
        target = f"test-{group}"
        if not re.search(r"^" + re.escape(target + ": " + source) + r"(?:\s|$)",
                         makefile, re.MULTILINE):
            raise ValueError(f"Missing source prerequisite for {target}")
        tests = named_tests((reference / source).read_text(encoding="utf-8"), source)
        rows.extend([group, source, name, target,
                     "stress-only" if group == "stress" else "regular",
                     STAGES[group]] for name in tests)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    reference = parser.parse_args().reference.resolve()
    sha = subprocess.check_output(
        ["git", "-C", str(reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    rows = read_tsv(
        ROOT / "docs/reference-c-tests.tsv",
        ["group", "c_source", "c_test", "make_target", "suite", "planned_stage"],
    )
    if rows != inventory(reference):
        raise SystemExit("Full C test inventory differs from pinned source")
    regular = sum(row[4] == "regular" for row in rows)
    stress = len(rows) - regular
    print(f"C test inventory: {regular} regular, {stress} stress-only, "
          f"{len(set(row[0] for row in rows))} groups")
    names = [row[2] for row in rows if row[0] == "transform"]
    coverage = read_tsv(
        ROOT / "docs/protocol-test-coverage.tsv",
        ["c_test", "coverage", "rust_test", "boundary"],
    )
    counts = verify_coverage(coverage, names)
    print("Protocol coverage inventory: " + ", ".join(
        f"{counts[key]} {key}" for key in ("mapped", "partial", "deferred")))


if __name__ == "__main__":
    main()
