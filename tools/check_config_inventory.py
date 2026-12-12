#!/usr/bin/env python3
"""Check the frozen C runtime environment inventory, not parser parity."""
import argparse
import csv
from pathlib import Path
import re
import subprocess

REFERENCE = "299ed4f8fea83c85a96f3096c50a36eda74a0e95"
ROOT = Path(__file__).resolve().parents[1]


def array(source, name):
    match = re.search(r"\b" + name + r"\[[^\]]*\]\s*=\s*\{(.*?)\}", source, re.S)
    if not match:
        raise ValueError(f"Missing reference array: {name}")
    return re.findall(r'"([A-Z][A-Z0-9_]+)"', match.group(1))


def extract(reference):
    source = (reference / "src/main.c").read_text()
    header = (reference / "src/transform.h").read_text()
    profiles = re.search(r"#define\s+AWG_MAX_PROFILES\s+(\d+)", header)
    if not profiles or int(profiles.group(1)) != 4:
        raise ValueError("Reference profile count changed")
    # Explicitly cover indirect getenv sites in the frozen source.
    calls = re.findall(r"\bgetenv\s*\(([^;\n]*)", source)
    if len(calls) != 47:
        raise ValueError(f"Unexpected getenv site count: {len(calls)}")
    for path in (reference / "src").glob("*.c"):
        if path.name != "main.c" and not path.name.startswith("test_"):
            if re.search(r"\bgetenv\s*\(", path.read_text()):
                raise ValueError(f"Additional environment consumer: {path.name}")
    keys = set(re.findall(r'\bgetenv(?:_required)?\(\s*"(AWG_[A-Z0-9_]+)"', source))
    for name in ("names", "tx_env", "rt_env"):
        keys.update(array(source, name))
    cps = array(source, "suf")
    if len(cps) != 5:
        raise ValueError("Unexpected CPS inventory")
    keys.update("AWG_" + suffix for suffix in cps)
    stage = source.split("static int parse_fb_stage(", 1)[1].split(
        "static void report_unemulated_env(", 1
    )[0]
    suffixes = set(re.findall(
        r'(?:fb_name|fb_required|fb_hrange)\(nb, stage, "([A-Z0-9_]+)"', stage
    ))
    suffixes.update(cps)
    if len(keys) != 63 or len(suffixes) != 15:
        raise ValueError("Reference inventory shape differs")
    for prefix in ("FB", "FB2", "FB3"):
        keys.update(f"AWG_{prefix}_{suffix}" for suffix in suffixes)
    return keys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", type=Path, required=True)
    args = parser.parse_args()
    sha = subprocess.check_output(
        ["git", "-C", str(args.reference), "rev-parse", "HEAD"], text=True
    ).strip()
    if sha != REFERENCE:
        raise SystemExit(f"Wrong reference revision: {sha}")
    keys = extract(args.reference)
    with (ROOT / "docs/config-inventory.tsv").open(newline="") as stream:
        rows = list(csv.DictReader(stream, delimiter="\t"))
    listed = [row["key"] for row in rows]
    if len(listed) != len(set(listed)) or any(not v for row in rows for v in row.values()):
        raise SystemExit("Duplicate or incomplete inventory row")
    if set(listed) != keys:
        raise SystemExit(f"Missing: {sorted(keys - set(listed))}; extra: {sorted(set(listed) - keys)}")
    if any(row["status"] != "planned" for row in rows):
        raise SystemExit("Inventory stage must not claim implementation parity")
    print(f"Reference {sha}: {len(keys)} environment names mapped; implementation parity not yet tested")


if __name__ == "__main__":
    main()
