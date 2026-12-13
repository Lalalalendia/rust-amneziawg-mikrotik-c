"""Calibrated offered-load plan for the localhost GSO-only experiment."""
import csv
from itertools import product

FRACTIONS = (60, 80, 95)
CEILING = 350_000
QUANTUM = 1000
DIRECT_FIELDS = ("bytes", "target_pps", "planned", "attempted", "accepted",
                 "received", "loss", "skipped_slots", "elapsed_ns",
                 "sender_cpu_ns", "receiver_cpu_ns", "tail_received")
PLAN_FIELDS = ("bytes", "percent", "target_pps", "pre_limit_pps", "ticks_per_second")


def plan_rates(limit_pps):
    rates = tuple((limit_pps * fraction // 100 // QUANTUM) * QUANTUM
                  for fraction in FRACTIONS)
    if rates[0] < 10_000 or len(set(rates)) != len(FRACTIONS):
        raise ValueError(f"insufficient direct calibration: {limit_pps} PPS")
    return rates


def preflight(calibration, plan, sizes, probe, hz):
    """Freeze each size's targets before any owner measurement."""
    rates = {}
    with calibration.open("w", newline="") as stream, plan.open("w", newline="") as out:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(("phase", "repeat", *DIRECT_FIELDS))
        targets = csv.writer(out, lineterminator="\n")
        targets.writerow(PLAN_FIELDS)
        for size in sizes:
            limits = []
            for repeat in range(2):
                row = probe(size, CEILING)
                writer.writerow(("pre", repeat, *row))
                limits.append(row[5] * 1_000_000_000 // row[8])
            limit = min(limits)
            rates[size] = plan_rates(limit)
            for fraction, rate in zip(FRACTIONS, rates[size], strict=True):
                targets.writerow((size, fraction, rate, limit, hz))
                writer.writerow(("pre", 0, *probe(size, rate)))
            stream.flush()
            out.flush()
    return rates


def postflight(calibration, rates, probe):
    with calibration.open("a", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        for size, targets in rates.items():
            for rate in targets:
                writer.writerow(("post", 0, *probe(size, rate)))
            for repeat in range(2):
                writer.writerow(("post", repeat, *probe(size, CEILING)))
            stream.flush()


def read_plan(calibration, plan, sizes):
    """Reconstruct the frozen plan and validate every calibration key."""
    with calibration.open() as stream:
        controls = list(csv.DictReader(stream))
    ledger = {}
    for row in controls:
        n = {k: int(row[k]) for k in DIRECT_FIELDS}
        key = (row["phase"], int(row["repeat"]), n["bytes"], n["target_pps"])
        assert key not in ledger
        assert n["planned"] == 2 * n["target_pps"]
        assert n["attempted"] + n["skipped_slots"] == n["planned"]
        assert 0 < n["received"] <= n["accepted"] <= n["attempted"]
        assert n["received"] + n["loss"] == n["accepted"]
        assert 0 <= n["tail_received"] <= n["received"] and n["elapsed_ns"] > 0
        ledger[key] = n
    expected = set(product(("pre", "post"), range(2), sizes, (CEILING,)))
    rate_keys, healthy, drift = set(), {}, {}
    with plan.open() as stream:
        plans = list(csv.DictReader(stream))
    assert len(plans) == len(sizes) * len(FRACTIONS)
    hz_values = {int(row["ticks_per_second"]) for row in plans}
    assert len(hz_values) == 1 and min(hz_values) > 0
    for size in sizes:
        limits = {}
        for phase in ("pre", "post"):
            rows = [ledger[(phase, repeat, size, CEILING)] for repeat in range(2)]
            limits[phase] = min(r["received"] * 1_000_000_000 // r["elapsed_ns"] for r in rows)
        drift[str(size)] = 100 * (limits["post"] / limits["pre"] - 1)
        rates = plan_rates(limits["pre"])
        actual = {(int(r["percent"]), int(r["target_pps"]), int(r["pre_limit_pps"]))
                  for r in plans if int(r["bytes"]) == size}
        assert actual == {(fraction, rate, limits["pre"])
                          for fraction, rate in zip(FRACTIONS, rates, strict=True)}
        for rate in rates:
            key = (str(size), str(rate))
            rate_keys.add(key)
            rows = [ledger[(phase, 0, size, rate)] for phase in ("pre", "post")]
            expected.update((phase, 0, size, rate) for phase in ("pre", "post"))
            healthy[key] = all(
                0.95 * rate <= r["accepted"] * 1e9 / r["elapsed_ns"] <= 1.02 * rate
                and 1000 * r["loss"] <= r["accepted"] for r in rows)
    assert set(ledger) == expected
    return rate_keys, healthy, drift, hz_values.pop()


def matched(offered_a, offered_b, target, direct_ok):
    return (direct_ok and 0.95 * target <= offered_a <= 1.02 * target
            and 0.95 * target <= offered_b <= 1.02 * target
            and abs(offered_b / offered_a - 1) <= 0.02)


def compare_rows(rows, healthy, drift, hz, path, pair_map=None):
    """Report each repeat, including unmatched cases; never filter raw data."""
    if pair_map is None:
        pair_map = {"c_plain": "c_gso", "plain_8": "gso_8", "plain_16": "gso_16"}
    keys = ("sample", "backend", "direction", "bytes", "target_pps")
    lookup = {tuple(row[k] for k in keys): row for row in rows}
    pairs = count = 0
    with path.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(("sample", "pair", "direction", "bytes", "target_pps",
                         "direct_ok", "matched", "direct_ceiling_drift_pct",
                         "offered_off", "offered_on", "pps_off", "pps_on",
                         "loss_off_pct", "loss_on_pct", "cpu_off_ns", "cpu_on_ns"))
        for key, off in sorted(lookup.items()):
            sample, backend, direction, size, target = key
            if backend not in pair_map:
                continue
            on_backend = pair_map[backend]
            on = lookup[(sample, on_backend, direction, size, target)]
            data = []
            for row in (off, on):
                accepted = int(row["accepted"])
                received = int(row["received"])
                elapsed = int(row["sender_elapsed_ns"])
                data.append((accepted * 1e9 / elapsed, received * 1e9 / elapsed,
                             100 * (accepted - received) / accepted,
                             int(row["owner_ticks"]) * 1e9 / hz / received))
            a, b = data
            direct_ok = healthy[(size, target)]
            valid = matched(a[0], b[0], int(target), direct_ok)
            pairs += 1
            count += int(valid)
            writer.writerow((sample, backend, direction, size, target,
                             int(direct_ok), int(valid), f"{drift[size]:.3f}",
                             *(f"{v:.3f}" for v in (a[0], b[0], a[1], b[1],
                                                   a[2], b[2], a[3], b[3]))))
    return count, pairs
