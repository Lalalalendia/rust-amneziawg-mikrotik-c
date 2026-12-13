"""Validate GRO and ordinary TX lifetime reports from the experimental owner."""
import csv

from gso_report import parse_report as parse_tx_report

FIELDS = ("direction", "enabled", "calls", "messages", "aggregates",
          "segments", "mapped", "pending", "peak")


def parse_report(data, requested):
    rows = []
    for line in data.decode("ascii").splitlines():
        fields = line.split(",")
        if len(fields) != 10 or fields[0] != "gro-report":
            raise ValueError(f"unexpected GRO report: {line!r}")
        direction, *values = fields[1:]
        values = list(map(int, values))
        enabled, calls, messages, aggregates, segments, mapped, pending, peak = values
        if (min(values) < 0 or enabled not in (0, 1)
                or messages > calls or aggregates > messages
                or not messages + aggregates <= segments <= messages + 63 * aggregates
                or mapped + pending != segments or pending > 63
                or not 0 <= peak <= 64
                or bool(peak) != bool(messages)
                or (peak > 1) != bool(aggregates)
                or peak > segments):
            raise ValueError(f"inconsistent GRO counters: {line}")
        if (not requested and enabled) or (not enabled and aggregates):
            raise ValueError(f"unexpected aggregation without GRO: {line}")
        rows.append([direction, *values])
    if len(rows) != 2 or {row[0] for row in rows} != {"outbound", "inbound"}:
        raise ValueError("missing or duplicate GRO direction")
    return rows


def finish(proc, requested, depth):
    output, _ = proc.communicate(input=b"\n", timeout=3)
    if proc.returncode != 0:
        raise RuntimeError(f"reported owner exited with {proc.returncode}")
    rx, tx = [], []
    for line in output.splitlines():
        (rx if line.startswith(b"gro-report,") else tx).append(line)
    return (parse_tx_report(b"\n".join(tx), False, depth),
            parse_report(b"\n".join(rx), requested))


def append(path, key, rows):
    with path.open("a", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        for row in rows:
            writer.writerow([*key, *row])
