# PACKET-FLOW-04J — combined transport entropy request

## Scope and hypothesis

Baseline main 85292d2d305d911a72fd588f5b1405b3250cec29. The range_hp outbound codec needs one OS entropy request for an eight-byte header draw and one for the random padding. In the initial #90 codec experiment, 1400-byte range_hp encode took 1242.83 ns before the inbound-only change. The fixed_hp control took 733.76 ns. These are isolated operation times, not adapter CPU or throughput estimates. The difference is motivation, not proof of the cost of one system call.

This independent candidate changes only outbound transport with a non-singleton header range and 1..64 bytes of padding. It requests eight bytes plus the padding in a bounded 72-byte Zeroizing scratch, uses disjoint portions, preserves the existing u64 modulo mapping and copies padding only after successful completion. Same OS entropy source, no cached PRNG, no reused random bytes, no new dependencies or unsafe code. Actual kernel call count depends on the entropy implementation. Fixed headers, zero or >64-byte padding, handshakes, cookies and trailers retain the previous route. The 64-byte threshold is an experimental bound, not a measured optimum. Existing valid profile admission permits S4 up to 256; the remainder is still supported. No change to inbound ChaCha20 or scheduler.

## Failure behavior

The combined request is transactional: on entropy failure the destination is unchanged, no frame is returned, and the staging buffer is cleared. This intentionally differs from the old two-stage sequence's second-request failure (which cleared the active packet after the first request had succeeded). The combined request has not written to the caller's buffer at all. The original size checks remain before mutation. A subsequent crypt error still wipes the entire active packet, and the unused tail remains unchanged. No entropy retry or weaker fallback. The output must only be sent on successful conversion as before. This is a documented change to the entropy-error mutation contract for the new path, not an assertion of identical side effects.

## Verification and measurement

Five new unit tests: exactly one source invocation with disjoint sample/padding bytes; partial failure leaves padding intact; bounded staging and full u32 range; round-trip controls spanning zero/one/12/16/64/65/256-byte padding, fixed/ranged headers, HP where valid and native size boundaries; output capacity rejection before mutation and active-frame wipe for invalid short HP nonce. Existing independent C parity, security, repository and adapter gates remain necessary.

Extend the existing codec cost workflow rather than adding a duplicate job. Retain the frozen C reference (160 samples); build prior-base Rust and candidate using the same pinned toolchain and separate static-musl builds, alternate old/new/new/old on one logical CPU (640 Rust samples, 10 per group per revision). Save revision, binary and input hashes, host topology, affinity and CPU observations. If lockfile or probe source differs, record whole-revision-delta-not-isolated rather than silently treating that comparison as causal. Validate the complete profile/size/operation/repetition matrix. Manual runs use their own checked-out revision as baseline and are not an optimization A/B. Compare range_hp encode, fixed_hp and other unchanged controls; report median and range. The existing cost probe does not cover every eligible padding size. A later matched adapter A/B must verify whether the microprobe saving translates into delivered PPS/CPU at matched offered rates.

#90 remains independent, with its fresh CI running. No production service activation, no code merge and no new performance data for this candidate yet.
