# M04B–E — bounded conversion and cross-language checks

WireProfile takes an admitted primary or fallback profile and an explicit mode. Separate input and output slices prevent mutation of the caller's original. Initiation, response, cookie and transport messages use checked framing, fixed or ranged headers, optional padding, directional MAC1 rewriting, optional header protection, random handshake trailers and outbound cookie suppression. A prelude flag reports the additional work required before sending an initiation. This component sends nothing.

The independent process harness uses the frozen transform functions, synthetic public inputs and ephemeral pipes. It tests seven configurations (identity, fixed headers, ranges, header protection, protected and unprotected trailers, maximum padding), normal and reverse roles and eight message shapes. The C sender supplies a valid native message and its wire image. Rust restores the original exactly. Rust then converts the original with fresh randomness. C checks wire MAC1 on handshakes and restores the original byte-for-byte. Run python3 tools/check_wire_parity.py --reference PATH and cargo test --locked --example wire_parity.

## Decisions and limits

- Unknown native shapes are rejected instead of being passed through. Missing space fails before any output is written. Total output is capped at 1500 and at the caller's budget, including the prefix. This is a conservative component limit, not path MTU discovery.
- Random bytes use OS entropy. Exact random bytes, PRNG sequence and syscall cost differ from C. The window is clamped to output capacity. A future optimized source needs a separate nonce and resource review.
- A matching MAC1 can disambiguate a trailer. The reference's last-resort shape choice is preserved. No result establishes authenticated identity, replay protection or authority to learn a new peer. That belongs to native WireGuard and separate session rules.
- Each conversion copies the message once to the supplied output. Ambiguous protected handshake verification uses a cleared temporary array of up to 148 bytes. No performance claim.
- The harness does not exercise external AWG peers, CPS or junk emission, server peer selection, live profile changes or RouterOS. Keep the executable closed until the remaining runtime and acceptance gates are met.
