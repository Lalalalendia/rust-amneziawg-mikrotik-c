# CONCURRENCY-01: socket lifetime and destination consistency

Research package only; no runtime, dependency, packet format, router configuration or frozen C modifications. References: upstream [299ed4f8](https://github.com/timbrs/amneziawg-mikrotik-c/tree/299ed4f8fea83c85a96f3096c50a36eda74a0e95), [Kallyanbl4 PR 84](https://github.com/timbrs/amneziawg-mikrotik-c/pull/84), [Linux close(2)](https://man7.org/linux/man-pages/man2/close.2.html), [Rust I/O safety](https://rust-lang.github.io/rfcs/3128-io-safety.html).

## Evidence and contracts

The selected raw fd can outlive its OS resource (proxy.c lines 2629, 3181, 3316, 3745–3750); he_finish also closes the old descriptor. A release/acquire atomic integer is not ownership. A mutable client sockaddr must not be sampled independently for related packets. Test evidence is separate from assumptions about real-world frequency.

An independent local C11 pthread/socketpair model executed 100 repetitions each of close-before-send (EBADF), forced descriptor reuse (successful send to the wrong local socket), and read-lock protection (delivery before close). All 300 assertions passed on Linux x86-64. This is a separate model, not an upstream test or router benchmark.

The new reference probe calls the actual frozen he_finish and send_batch_gso functions, with a two-thread barrier-controlled selected-fd/replace/send sequence. It uses local AF_UNIX datagram pairs and synthetic bytes, not real handshakes or IPv4/IPv6 family switching. It requires successful delivery on both live resources as controls and expects EBADF on the selected retired fd. This is characterization of an immutable baseline; it is not acceptance of losing packets in the Rust implementation. It does not execute the full original c2s loop, tx thread, or the four fork regressions.

## Candidates

- A1 lock: read guard spans a bounded batch, writer waits. No DNS or blocking receive under this guard.
- A2 owner: one I/O worker owns the socket, bounded FIFO with capacity two, serialized replacement and batch completion. No concurrent writers.
- A3 arc: short read guard to clone a generation-tagged resource once per batch; replacement publishes a new immutable endpoint, existing owner references keep the old socket alive.

An old selected batch may finish on the old endpoint in A1/A3; A2 processes commands in submission order. In the actual runtime we must explicitly define stale-batch drop/drain policy, ordering, shutdown/cancellation, recovery generation and error handling. Ownership is necessary but does not prevent logical races or changes to a shared socket via connect. Use one immutable address/config snapshot per logical operation, including the slow path.

## Reproducible measurements

The example uses connected loopback UDP only. It validates count, length, sequence and contents of every datagram; no external traffic, random inputs or system-wide network configuration. Four tests cover before/after replacement, exclusion of a writer during a selected batch, Arc lifetime across two replacements, and owner FIFO order. Run cargo test --locked --example concurrency_probe. The separate read-only workflow compiles the reference characterization and runs the Rust tests and 60 release-mode samples: 3 candidates × 2 batch sizes (1/32) × 2 payload sizes (128/1200) × 5 samples, rotating candidate order. Each sample has 32 warm-up batches and 1024 measured batches. Raw CSV includes elapsed time and batch p50/p99; external time records process CPU and maximum RSS. Every batch is acknowledged and drained by the receiver before the next, so this measures closed-loop cost, not saturation throughput or concurrent recovery performance. No numerical performance winner until results exist. No Rust toolchain locally; CI execution is required.

## Acceptance and remaining work

M05/M06/M08 must provide safe resource ownership, consistent endpoint/generation, bounded queues and shutdown; no unscoped raw fd. M12 must port/adapt all four Kallyanbl4 regression cases, include original normal/reverse and sender-thread paths, rapid successive reconnect and concurrent address change, invalidated queued work, failure accounting, partial sends, both IP families, and model/stress tests with negative controls. M14/M15 must compare on hAP ax3 and hAP ax2 with the same traffic and settings, measuring loss, CPU, throughput, p99, memory and recovery. No claims of complete parity, real-device speedup or release readiness.
