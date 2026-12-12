"""Report compiler diagnostics without claiming absence of runtime faults."""
import collections
import json
from pathlib import Path
import sys


def main():
    directory = Path(sys.argv[1])
    counts = collections.Counter()
    records = []
    finished = False
    for line in (directory / "diagnostics.jsonl").read_text().splitlines():
        item = json.loads(line)
        if item.get("reason") == "build-finished":
            finished = item["success"] is True
        if item.get("reason") != "compiler-message":
            continue
        msg = item["message"]
        if msg["level"] not in ("warning", "error"):
            continue
        code = (msg.get("code") or {}).get("code") or "uncoded"
        spans = [
            {"file": s["file_name"], "line": s["line_start"]}
            for s in msg.get("spans", []) if s.get("is_primary")
        ]
        counts[(msg["level"], code)] += 1
        records.append({"level": msg["level"], "code": code,
                        "message": msg["message"], "locations": spans})
    if not finished:
        raise ValueError("Missing successful compiler completion record")
    result = {"commit": (directory / "commit.txt").read_text().strip(),
              "counts": [{"level": k[0], "code": k[1], "count": n}
                         for k, n in sorted(counts.items())],
              "diagnostics": records}
    (directory / "summary.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"counts": result["counts"], "total": len(records)}, indent=2))


if __name__ == "__main__":
    main()
