# M04A2 — bounded caller-owned storage

Introduce a protocol-independent active window over an initialized borrowed byte slice. The new buffer owner is already registered by the architecture policy. The native structural parser may borrow the active range and reuse its caller-provided size limit. No authentication, packet transformation policy, transport, allocator or new dependencies are introduced.

## Contract

- Private start/end offsets enforce an in-bounds range and an independent active-size limit. Constructor checks addition overflow and backing bounds before accepting the limit.
- Physical headroom/tailroom do not imply permission to grow: every append or prepend checks the active limit and backing capacity first.
- Successful growth copies only new input bytes; it does not shift or copy the existing active body. Trims change offsets only. Failed growth and trims leave both layout and all backing bytes unchanged.
- Views expose only initialized active bytes. Mutable access cannot change their length. Removed or unused storage is not erased; pool reset, reuse isolation and secret clearing require separate policies before runtime integration.
- Debug contains structural lengths, not data. No product unsafe. The caller chooses storage and limits; no assumption of a particular interface MTU or on-device capacity.

## Acceptance

Six Rust tests cover 1,000 constructor combinations, extreme usize overflow, 11,400 valid small-layout/edit combinations with independent reference model and whole-storage comparison, chained edits and address identity, empty windows, structural native parsing and redacted diagnostics. All data is synthetic and offline. No C-transform parity or real network behavior is claimed. The code review establishes no explicit heap allocation or existing-body copy in this wrapper; future resource benchmarks must measure actual execution.

This package prepares reusable storage for later stages. M04A is not fully accepted until the relevant parser and integration gates pass; M04D and M05B remain separate. Runtime availability stays false.
