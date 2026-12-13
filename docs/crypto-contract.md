# M03A — cryptographic primitive selection and acceptance contract

Reference is [the frozen C revision](https://github.com/Lalalalendia/amneziawg-mikrotik-c/tree/299ed4f8fea83c85a96f3096c50a36eda74a0e95). This package selects libraries and inventories reference tests. It does not implement a VPN, packet transforms or CPS generation. Native RouterOS WireGuard continues to own WireGuard authentication, key exchange and encryption; no private WireGuard key handling is introduced.

## 1. Decisions

| C component | Selected Rust direction | Verification before runtime integration |
|---|---|---|
| base64.c | existing base64 0.22.1 | exact synthetic 32-byte output; strict malformed input behavior documented in M02 |
| blake2s.c | RustCrypto blake2 0.10.6 | unkeyed Blake2s256; native Blake2sMac with 16-byte output parameter (not a truncated 32-byte digest or HMAC); known-answer tests |
| chacha20.c | RustCrypto chacha20 0.9.1 | standard IETF 96-bit nonce; checked offset/length and exhaustion handling; RFC 8439 vectors |
| fastrand.c | separate non-security and security randomness interfaces | security-sensitive entropy obtained from OS; no time/address-derived fallback; deterministic fixtures only in tests |
| key lifetime | zeroize 1.8.2 and chacha20 zeroize feature where applicable | review ownership and secret copies; no claim that arbitrary compiler/OS copies are erased |
| cps.c | bounded parser, separate validated representation and rendering | differential syntax acceptance; explicit caller time/entropy inputs; size limits, malformed inputs and deterministic tests |

Versions and registry checksums are recorded in [crypto-library-selection.tsv](crypto-library-selection.tsv). The four proposed new direct dependencies were checked against the crates.io index for exact version and non-yanked status, and their versioned upstream APIs were inspected. These are selected compatible-version candidates, not a claim of latest versions or completed dependency acceptance. base64 is already in the product. M03B must create a reproducible lockfile, inspect transitive dependencies and licenses, run RustSec and build on stable/MSRV 1.85.0. No new dependency is added by M03A. Cross-compilation and real target execution (especially ARMv5) remain gates in M13.

Sources:
- [blake2 0.10.6 source](https://github.com/RustCrypto/hashes/tree/blake2-v0.10.6/blake2)
- [chacha20 0.9.1 source](https://github.com/RustCrypto/stream-ciphers/tree/chacha20-v0.9.1/chacha20)
- [getrandom 0.2.17 source](https://github.com/rust-random/getrandom/tree/v0.2.17)
- [zeroize 1.8.2 source](https://github.com/RustCrypto/utils/tree/zeroize-v1.8.2/zeroize)

## 2. Boundaries

Keep generic cryptographic primitives separate from configuration, transport and protocol semantics. Use existing library primitives rather than reimplementing cryptographic rounds. Provide fallible APIs for invalid inputs and resource exhaustion. Do not expose raw secrets in Debug, errors, traces or CI artifacts. Use caller-owned bounded buffers where possible. Do not infer constant-time behavior, no allocation, security certification or performance from a dependency name alone.

C fastrand is noncryptographic. The C startup fallback if system entropy is unavailable is deliberately not retained; secure-randomness failure must be propagated. For the cryptographic stream, never permit counter wrap/reuse. Test deterministic streams and failure paths without substituting test entropy for production entropy. Preserve observed valid behavior only where it is safe; document stricter rejection separately. Actual kernel RNG support and resource limits must be tested on target systems.

## 3. M03B acceptance split

- M03B1: generic BLAKE2s and base64 known-answer tests, including empty input, block boundaries, keyed output and malformed encodings.
- M03B2: generic ChaCha20 vectors, input length and offset bounds, entropy error propagation, secret ownership and cleanup. Reference test inventory does not include a standalone fastrand suite; add independent synthetic tests for its required nonsecurity semantics and security boundaries.
- M03B3: CPS syntax and size validation first, with separate rendering acceptance. Reuse the frozen C test inventory; do not make real external network requests in unit tests.
- M03C: inspect allocations/copies and perform comparable primitive benchmarks. Separate cryptographic correctness, protocol compatibility and throughput acceptance.

Protocol-specific authentication and packet integration belong to M04, not the generic primitive layer. No WireGuard reimplementation is in scope.

## 4. Reference test tracking

[crypto-test-inventory.tsv](crypto-test-inventory.tsv) lists all 46 executed named cases in the four dedicated C test groups. CI verifies the inventory against the exact reference revision and runs the existing C suites. Rows are reference-only until corresponding Rust tests or justified replacements are reviewed. This inventory does not include every crypto-related test in transform/session/performance suites, which remain separate acceptance work. Existing M02 key decoding tests are recorded in their own evidence, not silently counted as a complete migrated C suite.
