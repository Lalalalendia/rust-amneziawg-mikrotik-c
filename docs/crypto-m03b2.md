# M03B2 — generic stream and system entropy boundaries

Adds the selected chacha20 0.9.1, getrandom 0.2.17 and zeroize 1.8.2 dependencies, with the cipher zeroize feature. Nine new locked registry packages, including platform-target dependencies, were checked against non-yanked index entries. CI must verify the assembled lockfile with --locked, check licenses and RustSec, and build on stable/MSRV. Target ARM execution remains M13.

The generic stream wrapper uses the library's checked interfaces and caller-owned output slices. It does not implement a protocol, authenticate data or manage nonce uniqueness. Capacity checks reject counter exhaustion before modifying destination bytes; the library conservatively reserves the final counter value. No independent cipher rounds. The six corresponding C tests are represented by RFC vectors, cross-block and round-trip properties, with an additional exhaustion test. These are candidate mappings, not accepted until CI passes.

Entropy uses only the OS source; failure clears the destination and returns a static error. There is no time/address-derived fallback. A seed is returned in a Zeroizing array. Unit tests exercise synthetic partial failure and success; the host OS source has a smoke test. The C noncryptographic generator and stateful random-stream scheduling are not ported by this package; decide on a separate interface only when a consumer requires it. No network or packet generation.

Key32 now clears its owned array on drop, including partial hex decoding on error. Base64 decoding uses a fixed-size zeroizing scratch array rather than a temporary heap Vec. Existing strict 32-byte key admission tests remain applicable. The library's cipher context cleanup is enabled. This does not erase original environment strings, filesystem buffers, moved values, compiler-generated copies or all library internals, and does not prove complete secret lifetime management. Review those issues in M03C/M12D.

M03B remains open for CPS parser acceptance, bounded rendering contracts and further reviewed migration coverage. Runtime availability is unchanged.
