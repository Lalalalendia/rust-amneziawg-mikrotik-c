# PACKET-FLOW-03B — boundary attribution and codec-free control

Evidence from run 49117277154 (#66, fc64e96067e2791e69954b6cdf85185a4b4aa45b): 48 validated synthetic local samples. At target 20k and 80k PPS both implementations delivered all accepted datagrams. At target 200k PPS, actual offered was only ~143–150k/s, limited by Python sender; this is not a measured maximum. Pooled losses (two repeats each, percentage of accepted, not planned) and approximate delivered PPS (total received / 4 scheduled seconds):

| Native bytes / direction | C loss | Rust loss | C delivered PPS | Rust delivered PPS |
|---|---:|---:|---:|---:|
| 64 outbound | 0% | 17.21% | 150066 | 122222 |
| 64 inbound | 0% | 16.97% | 149580 | 122599 |
| 1400 outbound | 0.008% | 23.25% | 144502 | 109813 |
| 1400 inbound | 0% | 24.04% | 143892 | 108965 |

Rust owner consumes approximately one logical CPU in idle and across offered loads; C idle ticks are zero at 100 Hz resolution and load-dependent. At 20k PPS C owner ~25% of one logical CPU. No claim about total system CPU, exact zero consumption, end-to-end capacity or real router. C defaults may enable GRO/GSO, actual use is unmeasured.

## Control experiment

Stacked on #66, not production. Keep the 48-row original baseline intact on its original revision. Compare three backends under matched identity profile: actual frozen C (normal mode with H1–H4 identity, no padding, no HP), Rust FixedAdapter (identity codec still copies and validates), and Rust UdpBridge.step (opaque datagram relay, directly receives into queue slot; no scratch or codec). Relay is only a localhost test binary, not a feature-equivalent replacement and does not change validation or production runtime. All endpoints are explicit localhost addresses; no external traffic.

Two sizes, two directions, three target rates, two samples, three backends: 72 rows. Same owner CPU, generator and receiver on separate logical CPUs; two-second offered windows; one-second idle observation; same eight-slot Rust queues. Actual accepted and delivered rate, not target, are the denominators. C versus Rust retains scheduling and batching differences; mapped versus relay isolates the aggregate cost of conversion, scratch-copy/wipe and associated call path, not single operations. An identity profile differs from H4=400 in original #66, so rerun all three on the same host; do not subtract unrelated runs.

## Boundary counters

Snapshot Linux IPv4 UDP drop counters in /proc/<pid>/net/udp, matched by inode to sockets held by adapter; separately match the destination receiver socket. Snapshot after idle before load, again after the receiver drain. Record owner socket count, owner and receiver drop deltas, and remaining unexplained loss. A missing/changing inode set, decreasing counters, or inconsistent sum yields -1 (unknown); do not silently substitute zero. Counters are socket-level, kernel accounting may count SKBs rather than datagrams when offloads are active, so equality is evidence consistent with attribution, not proof of each packet's exact fate. No claim of measuring all veth, driver, queue, or kernel drops. The experiment is IPv4 loopback only. No timing instrumentation added to data path. The Python generator still limits offered PPS; this experiment locates loss rather than proving maximum throughput.

Acceptance: raw rows for all 72 keys, accounting identities, exact byte/source/sequence verification and distinct backend/profile definitions. Review counter coverage and reported unknowns. Then choose a network scheduler/batching candidate and a separate codec optimization after evidence; retain security contracts and frozen C reference. All tests are exploratory, pending CI.
