# Linux verification on 13 December 2026

## Paired UDP pilot

[Workflow 49100983489](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/actions/runs/49100983489)
used the pinned 299ed4f8 C tree and the [Rust owner at 7c0fe399](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/tree/7c0fe3998fb40d3c0847da01d3a4f77f7a4c6388).
The driver ran on logical CPU 0 and each owner on CPU 1. Both used static
musl builds. Six samples per size and implementation delivered 147,456
checked directional datagrams. The [raw data](paired-udp-20261213.csv)
includes each observation in execution order. Reproduce the table with
`python3 tools/summarize_paired.py docs/paired-udp-20261213.csv`.

The middle six columns report medians, including medians of the separate
sample percentiles. Rates count both directions. Round times include the
driver and a return trip. CPU ticks use 100 Hz. RSS is a terminal snapshot
in KiB. See [the exact methodology](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/blob/7c0fe3998fb40d3c0847da01d3a4f77f7a4c6388/docs/paired-udp-m14a.md).

| Owner | Bytes | Packets/s | p50 ns | p95 ns | p99 ns | CPU ticks | RSS KiB | Min packets/s | Max packets/s |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| c | 64 | 30400 | 64856 | 74869 | 78641 | 4 | 792 | 29500 | 34339 |
| rust | 64 | 124216.5 | 15362.5 | 16370 | 25024 | 3 | 412 | 108417 | 125762 |
| c | 512 | 30160.5 | 65219.5 | 75286 | 78175.5 | 5 | 792 | 29901 | 43728 |
| rust | 512 | 113819.5 | 16544.5 | 20822.5 | 26569 | 3 | 356 | 86906 | 117410 |
| c | 1400 | 29758.5 | 65850.5 | 76161 | 79376 | 4.5 | 792 | 29550 | 30038 |
| rust | 1400 | 107984 | 17719.5 | 18266.5 | 27574 | 4 | 268 | 105699 | 108871 |

The Rust example continuously polls even while idle. The C executable
uses its normal wait and worker strategy. The observed difference mixes
scheduling, implementation, compiler and feature set. Several intervals
last only three or four CPU ticks. A claim of lower CPU usage, a faster
language or a specific speedup on MikroTik would be unsupported. Repeat
with matched waiting behavior, long steady and idle periods, load driven
independently of responses, loss tracking and an identical profile on ARM.

## Static targets

[Workflow 49100685676](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/actions/runs/49100685676)
at da37456c used Rust 1.100.1. All four static binaries reported the
development version and refused service startup as required. Each test
run passed 48 tests in nine programs with zero failures and zero ignored.
The test cases are repeated across platforms. The measured executable
sizes exclude unused code removed by the linker.

| Target | Execution | Development binary bytes |
|---|---|---:|
| AMD64 | Native Linux | 382968 |
| ARM64 | QEMU cortex-a53 | 348416 |
| ARMv7 | QEMU cortex-a7 | 314000 |
| ARMv5TE | QEMU arm926 | 343672 |

These observations apply to the indicated revisions only. No physical
RouterOS container, actual WireGuard peer or long soak was involved.
