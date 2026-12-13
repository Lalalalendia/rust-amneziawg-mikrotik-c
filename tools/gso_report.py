"""Whole-owner-lifetime counters for the opt-in localhost GSO experiment."""
import csv

FIELDS = ("direction", "attempts", "gso_calls", "gso_segments", "retries",
          "fallbacks", "ordinary_calls", "ordinary_packets", "pending")


def parse_report(data, enabled, depth):
    rows = []
    for line in data.decode("ascii").splitlines():
        fields = line.split(",")
        if len(fields) != 10 or fields[0] != "gso-report":
            raise ValueError(f"unexpected owner report: {line!r}")
        direction, *values = fields[1:]
        values = list(map(int, values))
        attempts, calls, segments, retries, fallbacks, ordinary, packets, pending = values
        if (min(values) < 0 or attempts != calls + retries + fallbacks
                or not 2 * calls <= segments <= depth * calls
                or packets > depth * ordinary or fallbacks > 1 or pending > depth):
            raise ValueError(f"inconsistent owner counters: {line}")
        if not enabled and any((attempts, calls, segments, retries, fallbacks)):
            raise ValueError("GSO counters present in off control")
        rows.append([direction, *values])
    if len(rows) != 2 or {row[0] for row in rows} != {"outbound", "inbound"}:
        raise ValueError("missing or duplicate direction report")
    return rows


def finish(proc, enabled, depth):
    output, _ = proc.communicate(input=b"\n", timeout=3)
    if proc.returncode != 0:
        raise RuntimeError(f"reported owner exited with {proc.returncode}")
    return parse_report(output, enabled, depth)


def append(path, key, rows):
    with path.open("a", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        for row in rows:
            writer.writerow([*key, *row])
