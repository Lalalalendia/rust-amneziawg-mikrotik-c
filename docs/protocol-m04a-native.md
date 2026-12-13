# M04A1 — native structural message model

This package implements a borrowed, read-only view of the native WireGuard message framing. Source: pinned C reference 299ed4f8fea83c85a96f3096c50a36eda74a0e95, src/transform.h constants, src/transform.c:255–355 type/length predicates and src/proxy.c:3462–3470,3609–3633 index access. No key access, packet rewriting, authentication, traffic generation, sockets or routing decisions.

The parser checks a caller-supplied maximum length before reading any fields. The four-byte type word is read little-endian, not just its first byte. Fixed-size native messages have exact lengths 148, 92 and 64; native transport requires at least 32 bytes. This is the reference structural contract; it does not claim AEAD validation, ciphertext alignment or proof of peer identity. A native message view retains an immutable borrowed slice and untrusted typed header metadata. Diagnostic formatting exposes kind and length only.

Unknown, truncated, wrong-length and oversized inputs are distinct static errors. This is a classifier, not the C outbound transform: the reference may pass unrecognized input through unchanged, so an error here is not a decision to drop or forward it. Future runtime policy must explicitly address that behavior. The caller chooses the resource limit; 1500 is used for reference-sized fixtures, not a universal MTU decision. No runtime is enabled.

## Evidence

- 43 shared type/length/limit cases. The C probe projects the actual pinned constants and native recognition predicates; it does not invoke transform_outbound_profile. The Rust side runs the real parser and checks the caller limit separately.
- Exhaustive 0–1501 length sweep for all four message kinds (6008 structural cases).
- Exact header fields and endian checks, borrowed slice identity, full type-word checks, explicit caller limit and redacted diagnostics.
- Six Rust test functions. No new dependencies.

M04A remains pending CI acceptance and integration review. AWG-specific recognition, authentication, transformation and actual transport are separate later work. No full C/Rust protocol parity is claimed.
