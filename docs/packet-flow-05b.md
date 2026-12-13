# PACKET-FLOW-05B — GSO transmit prototype

Preparation branch based on the verified depth experiment #94 head 54af4539. This branch is not a PR, not integrated and not locally compiled. No new CI launched by opening a PR; wait for consolidation of #90/#92/#94 before starting the combined measurement.

## Behavior
Opt-in AWG_TEST_BATCH_GSO in the existing connected localhost mapped-batch example. Default off. Raw, in-place and directional drain remain independent; reject combinations with GSO. Per output queue, group the eligible pending prefix: equal-length nonempty datagrams and optionally one shorter nonempty tail; at most 64 segments and 65507 aggregate bytes. Preserve existing per-packet max size, peer, ordering and queue deadline. Reuse live output slots through iovec; no full payload concatenation. Use aligned ancillary storage and target libc CMSG helpers, with a native uint16 UDP_SEGMENT message. Only a complete successful byte count retires the run. WouldBlock/Interrupted retain it. On selected offload errors disable the experimental offload on that output queue and use ordinary sendmmsg; other errors abort. A successful but anomalous short byte count is treated as ambiguous ownership and aborts rather than risking duplicate retransmission. An ineligible head uses ordinary sendmmsg for the pending batch; this deliberately simple first candidate may miss later eligible groups. No adaptive rearm, receiver GRO, new runtime API or production behavior.

Tests authored in examples/loopback_batch/gso.rs: grouping and size/segment cap, accepted prefix/fallback/error disposition, and a real connected UDP exchange checking source, exact bytes and duplicates. These Rust tests have not run yet. Local environment has no rustc/cargo.

## Local API proof, separate from Rust
Linux 6.18.64 x86_64, Python socket.sendmsg with multiple buffers and UDP_SEGMENT ancillary uint16; receiver uses ordinary recvfrom and validates exact source and payload in order, then checks absence of extra packets. Seven cases:
| Packet lengths | Packets | GSO calls | Ordinary sends |
|---|---:|---:|---:|
|64,64,64,64,32|5|1|0|
|1400,1400,700,1400,1400|5|2|0|
|1400,1500,1400,0,64,64|6|2|2|
|65 x 64|65|1|1|
|48 x 1400|48|2|0|
|32|1|0|1|
|0,0|2|0|2|

132/132 datagrams correctly reconstructed. The local test used the same bounded grouping policy reimplemented in Python, not the Rust candidate. It establishes local API behavior only, not Rust correctness or a throughput gain against sendmmsg. Linux API reference: https://man7.org/linux/man-pages/man7/udp.7.html.

## Gate
Integrate with the final accepted depth and codec tree. Run rustfmt, unit/integration, libc ABI/target checks, exact source and sequence validation, and matched A/B with GSO on/off and frozen C offload on/off. Instrument actual GSO calls, segments, ordinary send calls, fallback causes; measure CPU, delivered PPS, loss at matched actual offered rates. No performance claim until that experiment runs. GRO receive is separate. Real MikroTik support and long-run/duplex/latency remain unverified.


## Instrumented GSO-only A/B

Add optional owner-local counters (GSO attempts, accepted calls and segments, retry and fallback counts, ordinary sendmmsg attempts and confirmed datagrams). No payload/key/address logging, no shared atomic packet counters. Both Rust off/on participants use the same reporting mechanism. A test-only stdin control byte ends the bounded owner loop and emits two CSV reports (outbound/inbound); totals cover the entire owner lifetime including startup, idle and drain, NOT exactly the measured CPU/PPS window. Pending output count is recorded at stop. Report parser rejects missing, duplicate or contradictory direction rows, invalid segment bounds and off-control GSO activity. Added parser unit tests, not yet run.

Frozen C source src/main.c parses AWG_NO_GSO (0/1). Compare C with GSO off and on, GRO disabled for both. Compare Rust GSO off/on at depths 8 and 16, fixed_pad/range_hp, both directions, 64/1400 native bytes, 80k/350k targets, three alternating repetitions: 288 adapter rows plus 8 direct controls, 384 directional Rust counter rows. Retain packet identity/source/sequence and drop accounting. Record actual observed GSO use and fallback; zero GSO segments means no observed activation, not performance evidence for successful offload. Stats are diagnostic and add small measurement overhead; both Rust conditions instrumented. No attribution of C GSO activation solely from the flag. Dedicated workflow packet-flow-gso.yml prepared on this branch, no PR/CI launched. This is separate from integrated codec/depth acceptance #100. For exact comparison transplant onto accepted current main, run all code/ABI and parser tests, then measure. No default changes or physical router claims.

## Stacked trial on synchronized INT2

The preparation experiment is now transplanted onto #100 head 1403b0965cc2b2250e9812a0e0c83cbd8be70936. This is a separate draft against the INT2 branch, not main; INT2 must pass and be integrated first. All GSO-specific paths are scoped to examples, the test harness and documentation. Moved the optional control-pipe helper into the GSO module and added checks of actual successful/fallback counters in the live socket unit test. The two Python report-parser tests ran successfully locally on the exact Git blobs 1d7891870d774c9cbe526b86e088e4def348c845 and 0e3bf40240a2b85158efd33b3084f9fb1cd2439e (verified using git hash-object). Rust compiler unavailable locally; fresh CI required. Dedicated GSO workflow, ordinary and protected regression controls must pass. GSO remains off by default; no production change or performance claim. The dedicated A/B measures enabled vs disabled on one built executable, not the combined codec improvement.


## Post-INT2 calibrated workload

INT2 merged as 59abd8b4 after final 14/14 CI, including the shared server codec. GSO corrected head 32d2b040 passed 9/9. Repeated run 49168220118 (288 rows, 384 counter rows, artifact 16698484864) on AMD EPYC 7763 Azure confirmed 11,211,738 GSO segments, 5,512,538 successful grouped calls, no retries or fallback, 10,399,704 ordinary datagrams, pending zero. Actual direct high-target offered PPS only 122826–151012; high-target outbound GSO on/off load differs by up to 12.61%. At high target 8/16 Rust pair medians satisfy 2% offered gate, all inbound, with mostly generator-limited zero/low losses; at 80k CPU changes -2.31% to +0.89%. No demonstrated substantial capacity gain or default selection.

Preserve prior raw measurements. This new sweep chooses three frozen target rates per profile/size from 60/80/95% of the smaller of two pre-run direct delivered rates at target350k; round down to 1000 PPS. Run direct at each frozen target before and after the matrix and two high-target direct probes after. Record plan, measured controls, drift, actual CPU tick frequency and all raw data. Compare each repetition individually: both offered rates within 95–102% of target, within 2% of one another, and pre/post direct at target with >=95% attainment and <=0.1% loss. Save matched/unmatched rows, no dropped data, no pass/fail based on speed. High-probe drift is diagnostic; no physical-core independence claim. If all valid target rates are sub-saturation, only low-load behavior is established. Same C controls and same Rust executable/depth8/16, two profiles/sizes/directions, three targets/repeats: 432 workload rows, 40 direct controls, 576 directional offload ledgers and 216 paired reports (144 Rust,72 C). No C activation inferred from configuration alone. All comparisons retain old default-off behavior and owner-lifetime counters. Prior ordinary/protected/depth modes keep fixed RATES and original formats. New helper and three unit tests authored; CI validates actual matrix from saved plan. This is a measurement improvement, not evidence of faster GSO. No production changes.
