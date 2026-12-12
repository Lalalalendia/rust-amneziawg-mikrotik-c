# M02B3 — remaining configuration inputs

The final input-inventory slice covers 61 names: 5 key/peer fields, 30 numeric/flag fallback fields, 20 primary and fallback CPS strings, and 6 compatibility-only fields. Combined with M02B1/B2, every one of the 108 names has an input-handling path on the candidate branch: 82 typed values, 20 raw CPS strings, 6 recognized but unsupported timing/padding values. This is not a complete validated configuration or proof of parity.

## Key handling

Use registry-verified base64 0.22.1 (no transitive dependencies) instead of a handwritten decoder. Accept canonical standard padded or unpadded 32-byte public keys; header key also accepts 64 hex digits. A zero header key is disabled. Reject excess padding, noncanonical unused bits and malformed encodings. The reference is more permissive for some malformed input. No WireGuard private key input or key generation. Peer-list processing preserves insertion order, deduplicates, caps at 256 unique peers and 64 KiB of input text. Server peer-file path is borrowed, not read. File size limits, combined inline/file deduplication and final peer requirements are M02C/D. Debug for key material and key inputs is redacted. Explicit memory clearing/key lifetime audit remains M03 work.

## Profile and compatibility handling

Fallback input stages are fixed at three, active on nonempty H1. Reject a gap or orphan fields rather than silently dropping later configuration (deliberate stricter behavior). Require H2–H4 and S1/S2, preserve S3/S4 defaults, header protection request and trailer flag. Cross-field range/padding/junk/key constraints are deferred to M02C. Template strings are borrowed and their Debug output is redacted; syntax validation and generation belong to M03. Unsupported native-WireGuard timing/content-padding fields are tracked by presence only. Reject-after warning metadata is calculated for valid ranges, but no timing or protocol behavior is enforced.

Source: pinned C main.c:66–80,98–304,398–521; base64.c; transform.c:16–80. Tests use synthetic values only. No networking, file access, environment mutation, protocol execution, or deployment. The runtime remains fail-closed.
