"""Validate scanner evidence; clone findings alone do not fail the job."""
import json
from pathlib import Path
import sys


def load_report(path):
    data = json.loads(path.read_text(encoding="utf-8"))
    stats = data["summary"]
    if not isinstance(data["groups"], list) or stats["groups"] != len(data["groups"]):
        raise ValueError(f"Invalid clone groups: {path.name}")
    if not isinstance(stats["files"], int) or stats["files"] < 0:
        raise ValueError(f"Invalid input count: {path.name}")
    return stats


def main():
    report = Path(sys.argv[1])
    if (report / "version.stdout").read_text().strip() != "doppelscan 0.9.0":
        raise ValueError("Unexpected analyzer version")
    positive = load_report(report / "positive.stdout")
    if positive["files"] != 2 or positive["groups"] < 1:
        raise ValueError("Positive control failed to detect a known clone")
    results = {}
    for scope in ("src", "tests"):
        expected = len((report / f"{scope}.sha256").read_text().splitlines())
        for mode in ("exact", "normalized", "near"):
            name = f"{scope}-{mode}"
            stats = load_report(report / f"{name}.stdout")
            if stats["files"] > expected:
                raise ValueError(f"{name}: scanned more files than manifest")
            if stats["files"] < expected:
                print(f"::warning::{name}: scanner counted {stats['files']} of {expected} files")
            results[name] = {"expected_files": expected, "summary": stats}
    summary = {"commit": (report / "commit.txt").read_text().strip(),
               "version": "0.9.0", "positive_control": positive, "scans": results}
    (report / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
