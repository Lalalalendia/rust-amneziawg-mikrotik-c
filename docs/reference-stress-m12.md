# Linux host evidence for M00C, M09A and M12

## C reference on 13 December 2026

Run `bash tools/reference_stress.sh PATH_TO_REFERENCE` at the repository root.
Use a trusted Linux test host with GNU tools, Git, Make, GCC, static glibc,
a merged /usr layout as on Debian amd64, IPv6 loopback, UDP segmentation
and permission to use bubblewrap. The script exports the exact pinned
revision from Git and builds in a temporary directory. Compilation is on
the host. The stress process has private /etc, /tmp and PID namespace.
It shares the host network namespace for local UDP tests. The default
state file and resolver fixtures exist only in the temporary filesystem.

The standard harness counts early returns as passes. On the first run,
he_empty_state_file_writes_nothing and remote_address_moves both reported
skips. The isolated run provides a writable hosts file and glibc multi
address lookup. The wrapper rejects skipped cases, a mismatch in names,
a duplicate test, a missing summary, a failed process or a test timeout.

[Full isolated run](reference-stress-linux.txt) on Linux 6.18.64 x86_64,
virtual AMD EPYC 9V74, nine CPUs available to the process, Debian GCC
14.2.0, static -O2 -flto, revision 299ed4f8fea83c85a96f3096c50a36eda74a0e95.
The stripped executable was 1,028,624 bytes. Its SHA-256 is in the log.
All 32 named cases ran. The regular 255 C tests are a separate target.

- Scale delivered 5,000,000 of 5,000,000 packets at 262.5 thousand packets/s.
  Sampled process RSS was 1,684 KiB at both endpoints of this test.
- The 1,400-byte loopback test delivered 500,000 packets per direction
  at 3,355.8 and 3,508.7 Mbit/s. These are individual host observations.
- The log retains the C IPv6 MTU warnings. This run does not characterize
  a physical link, prove absence of leaks or replace a long soak.

## Portable Rust UDP bridge

[Workflow run](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/actions/runs/49052897271)
for [PR 46](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/pull/46)
at head 7608839b on Ubuntu 24.04, Rust 1.100.1, release profile.
[All 30 rows](udp-loopback-linux.csv) cover 245,760 checked datagrams,
excluding warmup. The timed process reported 0.13 s user, 1.09 s system
and 2,052 KiB peak RSS. Each column below is the median of five sample
statistics. The latency covers two opposite deliveries and sender and
content checks on both sockets. Percentiles use nearest rank per sample.

| Family | Bytes | Combined packets/s | Pair p50 ns | Pair p95 ns | Pair p99 ns |
|---|---:|---:|---:|---:|---:|
| IPv4 | 64 | 196635 | 9894 | 10000 | 16795 |
| IPv4 | 512 | 191971 | 10218 | 10312 | 16953 |
| IPv4 | 1400 | 184865 | 10599 | 10747 | 17268 |
| IPv6 | 64 | 240509 | 8151 | 8227 | 14166 |
| IPv6 | 512 | 230801 | 8478 | 8587 | 14779 |
| IPv6 | 1400 | 222405 | 8782 | 8888 | 15390 |

This closed-loop benchmark measures ordinary UDP without protocol
conversion. The C and Rust workloads, hardware and sampling differ.
Use these records to reproduce each test separately. A performance
comparison requires a paired experiment on the same host and workload.
Independent interop and RouterOS acceptance remain open.
