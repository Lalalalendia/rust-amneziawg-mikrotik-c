# Behavioral parity inventory

Baseline commit 299ed4f8fea83c85a96f3096c50a36eda74a0e95. 106 tracked files; 8,229 physical lines of production C; 9,355 C test lines; 4,475 other test lines.

This is an initial subsystem inventory, not yet exhaustive field/function-level mapping.

| Area | C source/reference | Reference acceptance | Rust status |
|---|---|---|---|
| CLI/environment/defaults | src/main.c, docs/env.md | Exit codes, accepted inputs, failure cases | Not implemented |
| Encoding and primitives | base64, blake2s, chacha20, fastrand | Existing vectors, library audit | Not implemented |
| Template parsing | cps.c/.h | test_cps.c and invalid-input fixtures | Not implemented |
| Protocol versions and packet validation | transform.c/.h | test_transform.c and interop harness | Not implemented |
| Normal/reverse/server operation | proxy.c/.h, docs/server-mode.md | Multi-mode interop | Not implemented |
| Session and peer state | proxy.c/.h | test_session.c, test_stress.c | Not implemented |
| DNS/address handling | proxy.c/.h | test_dns.c | Not implemented |
| Persistence | proxy.c/.h | test_state.c | Not implemented |
| Endpoint lifecycle/recovery | proxy.c/.h | test_rotate.c, interop harness | Not implemented |
| MTU/buffering | transform.c/.h, proxy.c/.h | test_mtu.c | Not implemented |
| Linux batching/offloads | proxy.c/.h | test_gro.c, test_gso.c, test_perf.c | Not implemented |
| Logging and metrics | log.c/.h, proxy.c | Output contracts and redaction | Not implemented |
| CLI generator | tools/awg-gen.js | tests/awg-gen.test.js | Not implemented |
| Offline web configurator | docs/conf3.0.html, docs/configurator.html | tests/conf3*.test.js | Not implemented |
| RouterOS install/update/cleanup | docs/install.md, docs/update.md, configurators | Offline fixtures; real router gate | Not implemented |
| Packaging | Makefile, Dockerfile, scripts/ | Four architectures, OCI/classic archives | Not implemented |
| Interop and benchmark | bench/awg3-interop, bench/bench_profiles.c | Independent reference runs | Not implemented |

Reference test command: `make test` (13 targets); stress is separate. JS tests run with Node's test runner only after verifying the individual harness requirements. The C reference CI job is independent of Rust success. Physical router acceptance is separate from simulated tests.
