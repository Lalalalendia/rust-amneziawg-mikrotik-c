# M04E1 — complete C test registration census

Pin the existing reference revision, enumerate every C test source and its registered test names in Makefile target order. The manifest contains 287 named tests: 255 in thirteen regular groups, and 32 in the separate stress target. These are source registrations, not an assertion that all tests ran in this workflow.

The protocol coverage ledger contains 81 transformation tests: 7 partial mappings and 74 deferred. None is claimed completely mapped. Partial mappings deliberately distinguish native structural parsing and configuration checks from actual transform semantics. Existing primitive coverage remains separate.

CI verifies the exact reference SHA, target membership, declared/registered test agreement, complete ordered inventories and referenced Rust test names. Shared checking code avoids duplicating the primitive and protocol mapping validators. Eight positive/negative controls exercise the manifest validation itself. The existing regular C suite and Rust tests still run separately. The stress target is not executed by Foundation CI.

This is evidence infrastructure for M00B/M04E, not proof of protocol parity or stress acceptance. Generator, shell, web and physical-device tests remain separate. No runtime, dependencies or network behavior changed.
