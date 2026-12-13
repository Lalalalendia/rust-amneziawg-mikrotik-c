# M03B1 — generic BLAKE2s and Base64 acceptance

Adds the selected RustCrypto blake2 0.10.6 with default features disabled. The exact direct version and all eight new registry packages (including blake2 itself) are locked using non-yanked index entries and recorded checksums. The lockfile is assembled from verified registry metadata; cargo --locked on both toolchains and RustSec must confirm it before acceptance. No independent implementation of hash rounds. No protocol-specific MAC construction, WireGuard authentication, packet generation or networking.

The hash API returns fixed-size arrays. The keyed constructor takes an exact 32-byte array, satisfying the library key-size invariant, and requests native 16-byte BLAKE2s output. The parts API borrows input slices and does not concatenate them. No explicit heap allocation in the wrappers; allocation measurement and key-lifetime auditing remain M03C/M03B2. Do not claim that library internal key copies are zeroized.

## Named reference coverage

| C test group | Rust test file | Candidate mapping |
|---|---|---:|
| test_base64.c | tests/base64_vectors.rs | 3/3 named tests |
| test_blake2s.c | tests/hash_vectors.rs | 9/11 named tests |

Rust test names match the corresponding C names after removing the test_ prefix. The incremental case adds actual split-point coverage; the base64 case compares the known decoded bytes. Production key admission has separate stricter validation in M02. No need for a redundant production generic Base64 wrapper. The frozen C suite continues running unchanged.

Two protocol-specific C tests, test_compute_mac1_key and test_recompute_mac1, remain deferred to M04. This intentionally keeps crypto independent from the protocol layer. Of the 46 dedicated reference tests, 12 have corresponding candidate tests in this package; the remaining 34 are not claimed migrated. The inventory status remains reference-only pending reviewed acceptance.

M03B2 (ChaCha20 and entropy), M03B3 (CPS), M03C (resource/benchmark acceptance) and target execution still remain. No runtime is available.
