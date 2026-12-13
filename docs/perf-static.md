# M01E — PERF-STATIC

The pinned ast-grep 0.51.3 binary uses the same checksum as TOR's verified structural audit. Seven narrow syntactic rules inventory container construction, ownership copies, buffer copies, lock acquisition, explicit UDP bind and thread creation inside loops, and explicit unbounded standard mpsc channels. Each has a positive and negative control. A report failure, missing files/rules, unexpected output or failed control fails CI. Findings themselves remain advisory.

The scan includes committed src/*.rs recursively (including inline tests). It does not resolve types, aliases, macros, dynamic dispatch or execution frequency. Vec::new and clone do not necessarily allocate; a buffer copy or lock can be necessary. It does not detect every allocation or prove hot-path reachability. No automatic rewrites.

## Resource acceptance (M09/M14/M15)

Before optimization, record comparable C and Rust measurements under identical CPU/MTU/load/configuration. Report packets/s, throughput, loss, p50/p95/p99 latency, CPU, RSS, executable/image size, startup/recovery and steady-state memory. Add measured allocation/copy/syscall budgets per packet and bounded queue/session/pool tests. Derive regression thresholds from repeated baseline runs, not guessed percentages. Add failure cases for exhausted pools, slow receivers and socket errors.

The [portable bridge and reference observations](reference-stress-m12.md) are independent host measurements. Static diagnostics cannot certify throughput or zero allocations. The paired M14 workload is still required.
