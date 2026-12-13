# M02D — bounded input and redacted diagnostics

The file reader accepts an already-open regular file, rewinds it and reads at most 64 KiB plus one sentinel byte. It rejects oversized metadata before reading, and rechecks the actual byte count (including growth during reading). UTF-8 is required. Errors contain only the static field name and error class; Debug for loaded contents is redacted. Real-file tests cover empty, exact limit, oversized, invalid UTF-8, directory descriptors and integration with StartupConfig. No automatic arbitrary path opening is implemented; the future runtime must securely open and bind the descriptor to the configured path. The path label is not proof of identity. Concurrent writes are not prevented; operators must supply stable files. The loader does not enforce OS-level read deadlines.

Diagnostics are structured, bounded, and do not echo user-supplied values. Unsupported timing/padding options are recognized but not applied. Reject-after presence, malformed range and warning threshold are distinct. Requested real-time/spin conflicts and unresolved adaptive spin are reported, not silently fixed.

## Acceptance boundaries

- M02 covers the input inventory (108 names), typed/raw parsing, numeric profile constraints, startup aggregation, combined peer limits and bounded peer snapshots.
- The 33 shared numeric-profile cases exercise C/Rust acceptance decisions, including eight explicitly stricter Rust outcomes. Additional Rust tests are not by themselves proof of differential parity.
- Full environment and endpoint differential coverage, secure path opening, CPS parsing (M03), memory/key lifecycle, hardware-dependent admission and effective allocation budgets remain open. No runtime is available. Do not mark complete configuration parity or production readiness based on this package.
- Real-time hardware conflicts must be resolved before runtime construction, not merely logged. Test budgets are not approved router defaults.

No new runtime dependencies, unsafe code, network activity or router mutation.
