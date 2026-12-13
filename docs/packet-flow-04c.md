# PACKET-FLOW-04C — native load driver and direct calibration

## Accepted host evidence, not production acceptance

PR #73 corrected head c5cd8b6f, 11/11 workflows success. Repeat run 49123525168 confirmed wait mode's idle CPU and lower process CPU at low/moderate load. For 1400-byte outbound, C/busy/wait CPU: idle 0/100.5/0% within tick resolution; at 20k 23/100/27%; at 80k 60.25/100/66.75%; at 200k 75.25/99.75/87%. Delivery nearly equal within that runner.

PR #74 initial musl build failed because libc 0.2.180's musl mmsg flags parameter is unsigned. Fixed via inferred ABI cast in f9150d3e. All 7 workflows passed on corrected head; run 49126566402 produced all 96 rows. At target 350k PPS actual accepted ~143–154k/s; sender occupied one core. Approximate delivered PPS and pooled loss (two repeats per group):

| Native bytes/direction | C PPS / loss | mapped busy | raw relay | mapped wait | raw batch | raw batch wait |
|---|---|---|---|---|---|---|
| 64 out | 150283 / 0% | 122001 / 17.65% | 124097 / 16.50% | 122163 / 17.58% | 153278 / 0% | 154029 / 0% |
| 64 in | 150132 / 0% | 122194 / 17.51% | 123724 / 16.53% | 122416 / 17.52% | 153179 / 0% | 153642 / 0% |
| 1400 out | 144586 / 0% | 108568 / 24.32% | 114714 / 20.25% | 109258 / 23.96% | 140576 / 3.88% | 140119 / 4.07% |
| 1400 in | 144043 / 0.004% | 108679 / 24.13% | 114810 / 20.02% | 109755 / 23.43% | 138836 / 4.61% | 140682 / 3.56% |

Raw batch 1400 outbound improved delivered PPS 22.5% vs raw relay on the same host. Batch wait retains low idle CPU; at high load all owners were approximately one logical core. Unexplained loss zero in all reported groups, most drops at adapter sockets. This is not a full AWG performance result, nor does the small-packet advantage establish maximum capacity: raw batch does not run the codec, and offered rates differ. Large packet C still delivers more, with fewer losses. Cross-run host variance remains substantial.

## New control

Replace only the load generator and verifier hot path with a bounded native C helper. The adapter, frozen original, codec-free controls and identity profile remain unchanged. The native sender uses one nonblocking sendto per scheduled slot (late slots skipped, not caught up); receiver uses nonblocking recvmmsg with up to 32 entries and validates source address/port, exact length, type, receiver ID, sequence, duplicates and synthetic payload bytes. Both endpoints must be inherited IPv4 localhost UDP sockets; no external destinations. Output is a bounded binary sequence bitmap and timing/accounting header. No real traffic or credentials. Python remains the supervisor, checks accepted/received bitmap subset, computes losses and socket inode counters. Keep same 96 sample keys, rates, duration, affinity and alternating order.

Compile the native helper static musl, verify direct low-rate delivery first, then calibrate direct localhost UDP without the adapter at 64/1400 bytes and 200k/350k target with sender/receiver on the same logical CPUs as the adapter tests. Save direct-udp.csv and native checksum alongside samples.csv and host details. Direct calibration is not a theoretical ceiling or a subtraction of adapter cost: it has a different number of traversals and no owner. If offered target is missed or receiver drops appear, report that constraint. Native sender still uses individual syscalls; do not assume 350k/s will be achieved. CPU accounting remains approximate process CPU, not total system CPU. No latency histogram or physical router measurement.

Acceptance pending: native build and direct self-test, all four calibration rows, all 96 sample rows and invariant checks. Compare only within same-host run. Keep prior revisions reproducible. Before production integration review safe API/ownership, parity, full codec, batch partial send, deadlines, cancellation, and latency. This branch is stacked on #74; not merged or deployed.
