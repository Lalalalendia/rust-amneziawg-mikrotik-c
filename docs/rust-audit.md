# M01D — Rust audit and dependency policy

Compiler diagnostics and dependency security are distinct checks. The fixed audit compiler is Rust 1.100.1, independently of the product's MSRV. The production library and binary forbid unsafe code and deny unconditional panic/unwrap/expect/todo/unimplemented, dbg and mem-forget lints. This is an initial policy: a later narrowly isolated Linux backend may need an explicitly reviewed exception; the audit does not prove panic freedom, zero allocation or absence of deadlocks.

The broader Clippy pedantic/nursery/performance and Rust 2024 inventory is advisory and preserves structured diagnostics and compiler identity. Findings are reviewed with tests, not automatically fixed. Compiler failures fail CI. Test code is not subject to the production-only panic/unwrap gate.

Dependency security uses the same pinned cargo-audit 0.23.0 and cargo-deny 0.20.2 versions as TOR. Each tracked lockfile is audited separately, including standalone developer packages, with immutable lock snapshots, advisory database checks, source and license policy. A scan failure is not a successful audit. The advisory database evolves, so repeated scans can differ. No network secrets or deployment credentials are required.

No throughput, latency, memory safety beyond the language's guarantees, or runtime acceptance claim follows from a successful report. Dependency source/license exemptions and lint policy changes require separate review.
