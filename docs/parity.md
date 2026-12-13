# Behavioral parity inventory

Baseline commit 299ed4f8fea83c85a96f3096c50a36eda74a0e95. 106 tracked files; 8,229 physical lines of production C; 9,355 C test lines; 4,475 other test lines.

This subsystem inventory is supplemented by the exact Git file manifest (reference-files.tsv), C test registry (reference-c-tests.tsv), external harness registry (reference-external-tests.tsv), config inventory, primitive/protocol coverage ledgers, active-function census and CLI/startup termination inventories. It is not yet exhaustive function-level behavioral or error-path mapping.

| Area | C source/reference | Reference acceptance | Rust status |
|---|---|---|---|
| CLI/environment/defaults | src/main.c, docs/env.md | Exit codes, accepted inputs, failure cases | Runtime environment parsing/admission partial; generator CLI pending |
| Encoding and primitives | base64, blake2s, chacha20, fastrand | Existing vectors, library audit | Generic primitives and vector tests accepted; integration incomplete |
| Template parsing | cps.c/.h | test_cps.c and invalid-input fixtures | Bounded syntax and offline processing accepted; full parity incomplete |
| Protocol versions and packet validation | transform.c/.h | test_transform.c and interop harness | [Bounded conversion](protocol-m04-wire.md) verified in both directions with C. Independent interop pending |
| Normal/reverse/server operation | proxy.c/.h, docs/server-mode.md | Multi-mode interop | [Fixed peers in normal and reverse modes](runtime-fixed.md). Server loop pending |
| Session and peer state | proxy.c/.h | test_session.c, test_stress.c | [Bounded routing model](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/pull/44). No live multi-client routing |
| DNS/address handling | proxy.c/.h | test_dns.c | [Bounded refresh, startup and live family selection](dns-m07ab.md). Independent peer and device trials pending |
| Persistence | proxy.c/.h | test_state.c | [Bounded restart hints](restart-state-m07c.md) tested on Linux |
| Endpoint lifecycle/recovery | proxy.c/.h | test_rotate.c, interop harness | [Policy tests](https://github.com/Lalalalendia/rust-amneziawg-mikrotik-c/pull/45). Service integration pending |
| MTU/buffering | transform.c/.h, proxy.c/.h | test_mtu.c | [Bounded queues](transport-m05ab.md) and caller-supplied payload ceiling. Path MTU pending |
| Linux batching/offloads | proxy.c/.h | test_gro.c, test_gso.c, test_perf.c | Not implemented |
| Logging and metrics | log.c/.h, proxy.c | Output contracts and redaction | [Local events and resource accounting](lifecycle-m05c4.md). Full output parity pending |
| CLI generator | tools/awg-gen.js | tests/awg-gen.test.js | [39 active and four hidden options](generator-m10a.md). Reference CLI checks executed. Rust generation pending |
| Offline web configurator | docs/conf3.0.html, docs/configurator.html | 19 configurator JS harnesses | [Both pages inventoried](generator-inventory.tsv). [17 of 19 UI harnesses passed](reference-js-results.tsv). Port pending |
| RouterOS install/update/cleanup | docs/install.md, docs/update.md, configurators | Offline fixtures; real router gate | Not implemented |
| Packaging | Makefile, Dockerfile, scripts/ | Four architectures, OCI/classic archives | Not implemented |
| Interop and benchmark | bench/awg3-interop, bench/bench_profiles.c | Independent reference runs | [Separate Linux measurements](reference-stress-m12.md). Paired tests pending |

Reference test command: `make test` (13 targets, 255 named registrations); 32 named stress registrations belong to a separate target. The twenty JS files are standalone Node.js/jsdom harnesses, with custom pass/fail accounting, not necessarily Node's built-in test runner. The Bash test uses Docker and must be run only in a dedicated isolated environment. The source inventory is separate from the [offline JavaScript results](generator-m10a.md). The Docker harness is still pending. The C reference job also runs the Rust wire comparison harness. The isolated stress suite runs separately from regular CI. Physical router acceptance is separate from simulated tests.
