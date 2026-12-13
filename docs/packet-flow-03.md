# PACKET-FLOW-03 — independent offered-load pilot

Uses the existing frozen C executable and development Rust loopback_owner. No change to production source, configurations on physical routers or original C repository. C reference 299ed4f8fea83c85a96f3096c50a36eda74a0e95; Rust base 42f56794aa0921817a2aed8d16a17debdb567ee6. Both static musl builds, same Linux host and same single allowed logical CPU for the owner. Sender and receiver have separate logical CPUs and separate processes. SMT siblings may share a physical core; record host geometry. This is not a WAN or physical MikroTik benchmark.

The previous closed-loop pilot waited for the response before sending the next frame. This experiment schedules packets independently of receiver progress. One direction is driven at a time; it does not measure simultaneous duplex traffic. A synthetic, fixed-header, zero-padding, no-extra-extension profile is used for both. Startup/priming are outside measurement. The C auto CPU selection stays disabled to keep a one-logical-CPU comparison; its default GRO and GSO configuration is not disabled (actual activation/coalescing needs separate diagnostics). Rust still uses the fixed adapter polling example, not a feature-complete production service. This is a separate reference configuration from the earlier GRO-disabled test.

Two sizes (64 and 1400), two directions, three target rates (20k, 80k, 200k packets/s), two implementations and two alternating-order samples: 48 runs, 2 seconds scheduled offered load and 1 second observed idle per run. Each slot permits at most one send attempt; late slots are skipped rather than queued for catch-up. The receiver drains for another 300 ms. The target rate is NOT the actual offered rate: use accepted / sender_elapsed_ns, and record skipped slots and sender rejects. Sender accepted means the local send API returned the full length, not that the kernel or receiver guaranteed delivery.

Receiver checks exact source, length, message type, receiver ID, sequence and all payload bytes, rejects duplicates, and returns a bitmap of received sequences. Every delivered sequence must correspond to an accepted sender sequence. Report distinct counts:
- planned = attempted + skipped_slots
- attempted = accepted + sender_rejected
- accepted = received + loss (after drain)
- tail_received is a subset of received, after the scheduled load window.

No corruption, wrong address or duplicates are tolerated. Loss at high load is a measurement, not a test failure. A run with zero received fails validation. Report sender/receiver CPU separately, owner user+system ticks and wall window, idle ticks and elapsed interval, terminal RSS. Owner CPU is process CPU, not total kernel, NIC, softirq or VETH CPU. Report raw CSV and environment; do not infer true capacity if the generator or receiver saturates, target misses are substantial, or offered rates differ. Two repeats are a preliminary experiment only. No latency histogram in this pilot. A sustained, simultaneous duplex run with a faster generator and a CPU/loss breakdown plus real equipment are later gates.

Run python3 tools/packet_flow_open_loop.py --reference PATH --rust PATH on Linux with at least three allowed logical CPUs. GitHub CI verifies accounting identities and retains the evidence. No performance number or acceptance claim until the run actually succeeds.
