# M03C1 — primitive ownership review and paired microbenchmark

Scope: generic cryptographic primitives only, at the candidate commit. This does not implement the CPS renderer or the network runtime. All benchmark inputs are synthetic fixed test values; never reuse these values for real encryption. No network traffic, actual router configuration or user secrets.

## Ownership and cleanup review

| API | Source-level assessment | Remaining risk |
|---|---|---|
| BLAKE2s-256 / parts | borrowed input, fixed digest, no explicit heap allocation in wrapper | library internal copies and stack usage not measured |
| keyed BLAKE2s-128 | borrowed fixed-size key, native output length, fixed output array | internal keyed hash state lacks a demonstrated cleanup guarantee |
| ChaCha20 | caller-owned mutable slice, checked capacity before modification, cipher cleanup feature | nonce uniqueness is caller responsibility; backend and compiler copies need audit |
| entropy | caller-owned buffer, clears on failure | OS behavior and seed copies outside wrapper control |
| decoded keys | fixed-size scratch, owned Key32 cleared on drop | input strings, moved values and OS buffers not cleared by Key32 |
| CPS admission | bounded borrowed text and scalar shape | generation, allocation and full parity still unresolved |

The upstream zeroize 1.8.2 Zeroizing type derives Debug. Returning it directly from system_seed exposed the seed via ordinary debug formatting. Replace that return type with a private-field SystemSeed wrapper that provides redacted Debug and an explicit borrowed byte accessor. A synthetic regression checks both the exact redacted representation and the borrowed bytes. This closes a specific logging path, not every possible disclosure. No new dependencies.

## Measurement protocol

Compare unkeyed hash, keyed MAC and in-place generic stream calls, with 64, 1024 and 4096 byte synthetic inputs. Each executable does 10,000 calls per case; warm up once, collect five paired repetitions (90 measured rows), alternate which implementation runs first. Verify all nine rolling checksums match the unchanged pinned C implementation and remain stable across repetitions. These checksums guard against gross differences or removed work, not a substitute for known-answer tests. Input mutation, loop overhead, sampling and clock granularity are included in measurements.

Rust uses its committed release profile and pinned toolchain. C uses GCC/cc -O2 and separate translation units without LTO. This is a documented compiler/build difference, not a claim of equal optimization settings or a fair final product comparison. Compiler versions, CPU, OS, input sizes and commits are recorded, as are raw samples, medians, minima and maxima. Shared runner noise means no hard relative-performance threshold. Real C/Rust release-image, resource, CPU and router comparisons remain M14/M15.

The separate CI workflow uploads samples.csv and report.json. It fails on build errors, missing cases, mismatched checksums, invalid timings or timeouts. The source review is not an allocation measurement: per-call heap allocation counts, peak stack, whole-runtime RSS, and key lifetime remain open. No performance number should be claimed until the workflow produces evidence.

M03B remains incomplete because CPS rendering and the remaining reference test mappings are not yet accepted. M03C1 is a partial resource/measurement package, not closure of the roadmap milestone.
