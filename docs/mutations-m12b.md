# M12B — bounded offline mutation corpus

The standard all-targets test job replays these deterministic tests on
stable and the minimum supported Rust version. The inputs are synthetic.
There are 42,369 visits per toolchain. The count includes repetitions
across seeds and capacities. It does not measure branch coverage.

| Target | Visits | Invariant |
|---|---:|---|
| Local and remote endpoint parsing | 14,139 | Canonical local address, valid port ranges and query construction |
| Restart hints | 12,854 | Safe fallback, canonical serialization and configured ports only |
| Oversized restart files | 190 | Correct-looking records of length 67 through 256 are rejected |
| Template admission and rendering | 11,826 | Consistent validation, declared length and intact suffix |
| Wire decoder | 3,360 | Guard bytes, output capacity, structural parse of any accepted native message |

The text and restart sweeps visit every prefix, each one-byte deletion and
all 255 substitutions per position. Inputs for string APIs use lossy UTF-8
conversion. Restart records are tested as raw bytes. The wire cases use
seven profiles, two directions, four header locations, cut points, output
capacities and bit flips. The synthetic header patterns are unprotected.
Positive conversions of protected frames are covered by the separate
[wire comparison](protocol-m04-wire.md).

Run `cargo test --locked --test bounded_mutations` and
`cargo test --locked --example wire_parity bounded_mutations`.
No external peers, real configuration, files or generated secrets are
needed by the corpus. Coverage-guided fuzzing, sanitizer jobs and long
stateful sequences remain open.
