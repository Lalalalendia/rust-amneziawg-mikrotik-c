"""Check exact rule controls and full scan coverage, not runtime performance."""
from collections import Counter
import json
from pathlib import Path
import re
import sys

EXPECTED = ["awg-container-in-loop","awg-owned-copy-in-loop","awg-buffer-copy-in-loop","awg-lock-in-loop","awg-socket-create-in-loop","awg-thread-spawn-in-loop","awg-unbounded-channel"]


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def load(report, label, inputs):
    trace = (report / f"{label}.stderr").read_text()
    files = re.findall(r"scannedFileCount=(\d+),skippedFileCount=(\d+)", trace)
    rules = re.findall(r"effectiveRuleCount=(\d+),skippedRuleCount=(\d+)", trace)
    require(files == [(str(len(inputs)), "0")], f"{label}: file coverage {files}")
    require(rules == [(str(len(EXPECTED)), "0")], f"{label}: rule coverage {rules}")
    require(all(line.startswith("sg: ") for line in trace.splitlines() if line.strip()),
            f"{label}: unexpected stderr")
    rows = json.loads((report / f"{label}.stdout").read_text())
    require(isinstance(rows, list), f"{label}: invalid report")
    counts, seen = Counter(), set()
    for row in rows:
        rule = row["ruleId"]
        require(rule in EXPECTED and row["severity"] == "warning", "Unknown rule/severity")
        path = row["file"].removeprefix("/src/").removeprefix("./")
        require(path in inputs, f"Finding outside snapshot: {path}")
        location = row["range"]["byteOffset"]
        start, end = location["start"], location["end"]
        require(type(start) is int and type(end) is int and 0 <= start < end, "Invalid range")
        key = (rule, path, start, end)
        require(key not in seen, "Duplicate finding")
        seen.add(key)
        counts[rule] += 1
    return counts


def main():
    report = Path(sys.argv[1])
    require((report / "version.stdout").read_text().strip() in
            {"ast-grep 0.51.3", "sg 0.51.3"}, "Wrong analyzer version")
    inputs = {line.split("  ", 1)[1] for line in (report / "input.sha256").read_text().splitlines()}
    require(bool(inputs), "Empty product snapshot")
    positive = load(report, "positive", {"positive.rs"})
    negative = load(report, "negative", {"negative.rs"})
    require(positive == Counter(EXPECTED), f"Positive control: {positive}")
    require(not negative, f"Negative control: {negative}")
    counts = load(report, "snapshot", inputs)
    summary = {"commit": (report / "commit.txt").read_text().strip(),
               "files": len(inputs), "rules": len(EXPECTED),
               "positive_controls": sum(positive.values()), "negative_findings": sum(negative.values()),
               "by_rule": {rule: counts[rule] for rule in EXPECTED},
               "status": "ADVISORY_FINDINGS" if counts else "NO_FINDINGS"}
    rendered = json.dumps(summary, indent=2)
    (report / "summary.json").write_text(rendered + "\n")
    print(rendered)


if __name__ == "__main__":
    main()
