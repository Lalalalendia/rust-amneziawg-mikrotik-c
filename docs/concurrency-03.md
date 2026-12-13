# CONCURRENCY-03: bounded retirement contract

Research-only tests, not production networking code. No new dependency or public API. The reference baseline is unchanged.

## Prior evidence

[Second tour #26](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/pull/26#issuecomment-7663174511), [run 49047955194](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/actions/runs/49047955194): 6 tests, 40/40 samples, 20,480 replacements and 337,920 checked datagrams. Arc publication p99 for 32 x 1200 was 0.600 us vs 66.534 us for the read-guard model; delivery p99 was 94.600 us vs 77.879 us. This supports studying Arc further, not claiming a faster VPN or unconditionally lower latency.

## Proposed acceptance contract

A single send consumer owns one in-flight selection. A bounded queue contains generation identifiers and bounded batch descriptions, not socket owners. A queued ticket is accepted only if its generation is current at selection. An already-selected batch may finish against its original immutable endpoint; a later generation does not redirect that batch. The controller publishes strictly increasing generations, does not mutate an existing connected socket, and never holds the state lock during send. A stopped state rejects future publication and selection. Late failures affect recovery only if their generation still matches the live state, checked under the same lock as publication.

Five new tests:
- A stalled selected batch survives 64 successive replacements; weak references show only the selected retired resource and current resource remain alive after each publication, and only the current remains after the worker finishes. After stop no resource remains.
- A queue of capacity two rejects the third ticket; old queued tickets are rejected after publication, and only the fresh ticket arrives.
- Injected failure of a retired selection cannot trigger recovery of the new generation; failure of a current selection does, and publication clears that flag.
- Stop while a selection is alive retires the state, permits cleanup, rejects queued work and reopening, and ignores the retired failure.
- Repeated or decreasing generation identifiers are rejected.

The first two use real local UDP delivery controls. Failure classification is injected, not an actual failing kernel send. Weak references observe object lifetime, not RSS. A maximum of two published-resource objects is proved only at the tested checkpoints under this single-worker contract, excluding a newly prepared socket and kernel-internal state; the test does not prove a wall-clock bound if a worker stalls indefinitely. The production queue needs explicit packet-byte budgeting, cancellation and error/partial-send accounting. Stop is not a guarantee of zero post-stop in-flight sends; a join/drain policy and timeout are still required. Do not select a final runtime architecture until measured bounded backpressure, shutdown and real-target acceptance.

No physical-router benchmark, production feature or cryptographic protocol change. All prior tests and samples remain in the workflow.
