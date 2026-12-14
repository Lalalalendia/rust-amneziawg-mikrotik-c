"""Independent per-direction accounting for simultaneous UDP offers."""
from collections import Counter

NS = 1_000_000_000
BUCKET_NS = NS // 10
DURATION = 2
BASE = 80_000
SCENARIOS = {
    "outbound-only": (BASE, 0),
    "inbound-only": (0, BASE),
    "balanced": (BASE // 2, BASE // 2),
    "outbound-heavy": (BASE * 9 // 10, BASE // 10),
    "inbound-heavy": (BASE // 10, BASE * 9 // 10),
    "both-full": (BASE, BASE),
}


def accepted_buckets(bitmap, rate):
    """Scheduled 100 ms slot buckets, not hardware timestamps."""
    if rate <= 0 or len(bitmap) % rate:
        raise ValueError("invalid bucket inputs")
    count = len(bitmap) * 10 // rate
    buckets = [0] * count
    for slot, accepted in enumerate(bitmap):
        if accepted not in (0, 1):
            raise ValueError("invalid acceptance bitmap")
        if accepted:
            buckets[(slot * NS // rate) // BUCKET_NS] += 1
    return buckets


def summarize(rate, duration, tx, sent, rx, seen):
    attempted, sender_ns, sender_cpu_ns = tx
    tail, receiver_cpu_ns = rx
    planned = rate * duration
    if rate <= 0 or duration <= 0 or len(sent) != planned or len(seen) != planned:
        raise ValueError("invalid direction size")
    if any(bit not in (0, 1) for bit in sent + seen):
        raise ValueError("invalid bitmap")
    if any(received and not accepted for accepted, received in zip(sent, seen, strict=True)):
        raise ValueError("received sequence not accepted by its own sender")
    accepted, received = sum(sent), sum(seen)
    if not (0 <= received <= accepted <= attempted <= planned and 0 <= tail <= received):
        raise ValueError("inconsistent direction counts")
    if sender_ns <= 0 or sender_cpu_ns < 0 or receiver_cpu_ns < 0:
        raise ValueError("invalid time measurement")
    return {
        "target_pps": rate,
        "planned": planned,
        "attempted": attempted,
        "accepted": accepted,
        "skipped_slots": planned - attempted,
        "sender_rejected": attempted - accepted,
        "received": received,
        "loss": accepted - received,
        "tail_received": tail,
        "received_in_window": received - tail,
        "received_in_window_pps": (received - tail) / duration,
        "sender_elapsed_ns": sender_ns,
        "sender_cpu_ns": sender_cpu_ns,
        "receiver_cpu_ns": receiver_cpu_ns,
        "accepted_slot_buckets": accepted_buckets(sent, rate),
    }


def idle(duration):
    return {
        **dict.fromkeys((
            "target_pps", "planned", "attempted", "accepted", "skipped_slots",
            "sender_rejected", "received", "loss", "tail_received",
            "received_in_window", "received_in_window_pps", "sender_elapsed_ns",
            "sender_cpu_ns", "receiver_cpu_ns",
        ), 0),
        "accepted_slot_buckets": [0] * (duration * 10),
    }


def overlap(outbound, inbound):
    a, b = outbound["accepted_slot_buckets"], inbound["accepted_slot_buckets"]
    if len(a) != len(b):
        raise ValueError("unequal directional windows")
    return sum(bool(x and y) for x, y in zip(a, b, strict=True))


def validate_matrix(rows, backends, sizes, repeats):
    expected = Counter(
        (repeat, backend, size, name)
        for repeat in range(repeats)
        for backend in backends
        for size in sizes
        for name in SCENARIOS
    )
    actual = Counter(
        (row["repeat"], row["backend"], row["native_bytes"], row["scenario"])
        for row in rows
    )
    if actual != expected:
        raise ValueError("incomplete or duplicate duplex matrix")
    for row in rows:
        rates = SCENARIOS[row["scenario"]]
        for name, rate in zip(("outbound", "inbound"), rates, strict=True):
            direction = row[name]
            if direction["target_pps"] != rate or direction["planned"] != rate * DURATION:
                raise ValueError("incorrect offered-load split")
            if rate and not direction["received"]:
                raise ValueError("active direction delivered no datagrams")
        if all(rates) and row["overlap_100ms_buckets"] <= 0:
            raise ValueError("no concurrent accepted traffic demonstrated")
