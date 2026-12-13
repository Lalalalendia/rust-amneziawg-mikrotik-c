"""Shared source-level validation for the frozen reference and Rust mappings."""
import csv
from collections import Counter
import re

from check_profile_validation import ROOT


def named_tests(source, label):
    declared = re.findall(r"static void (test_[A-Za-z0-9_]+)\s*\(void\)", source)
    executed = [
        "test_" + name
        for name in re.findall(r"\bRUN_TEST\(\s*([A-Za-z0-9_]+)\s*\)", source)
    ]
    if not executed or len(executed) != len(set(executed)):
        raise ValueError(f"{label}: missing or duplicate test registrations")
    if sorted(declared) != sorted(executed):
        raise ValueError(f"{label}: declared/executed test mismatch")
    return executed


def read_tsv(path, header):
    with path.open(newline="", encoding="utf-8") as stream:
        reader = csv.reader(stream, delimiter="\t")
        if next(reader, None) != header:
            raise ValueError(f"{path}: unexpected inventory schema")
        rows = list(reader)
    if any(len(row) != len(header) or not all(row) for row in rows):
        raise ValueError(f"{path}: invalid inventory row")
    return rows


def verify_coverage(rows, expected_names, root=ROOT):
    if [row[0] for row in rows] != expected_names:
        raise ValueError("Coverage must enumerate the complete reference inventory in order")
    counts = Counter()
    for name, status, target, boundary in rows:
        counts[status] += 1
        if not boundary:
            raise ValueError(f"{name}: missing coverage boundary")
        if status == "deferred":
            if target != "-":
                raise ValueError(f"Deferred test has a misleading target: {name}")
            continue
        if status not in ("mapped", "partial"):
            raise ValueError(f"Unknown coverage class: {status}")
        path, separator, function = target.partition("::")
        if not separator or not re.fullmatch(r"tests/[a-z_0-9]+\.rs", path):
            raise ValueError(f"Invalid test selector: {target}")
        if not re.fullmatch(r"[a-z_0-9]+", function):
            raise ValueError(f"Invalid test name: {function}")
        source = (root / path).read_text(encoding="utf-8")
        pattern = r"(?m)^#\[test\]\s*fn\s+" + re.escape(function) + r"\s*\("
        if not re.search(pattern, source):
            raise ValueError(f"Missing Rust test: {target}")
    return counts
