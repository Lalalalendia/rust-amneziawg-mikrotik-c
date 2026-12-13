# M13C4B — two isolated build output trees

The optional path-filtered reproducibility workflow compares two locked release-profile development builds per Linux target (AMD64, ARM64, ARMv7, ARMv5). Both source directories come from the identical Git archive, not from a possibly modified worktree. Each build uses an empty independent output directory, pinned Rust 1.100.1, rust-lld, disabled incremental compilation, source/build path remapping and the source commit time as SOURCE_DATE_EPOCH. Cargo fetches locked dependencies before the experiment; the builds use --frozen. They share the runner, compiler, registry cache and operating system. This is not an independent-machine or independent-dependency-download reproducibility proof.

The report records the source revision, target, toolchain, host, epoch, both executable sizes and SHA-256 digests, ELF inspections, logs and final comparison status. The bytes must compare equal, and a negative control with an appended byte must compare unequal. No executable or image is uploaded. Test execution is a separate target-smoke workflow, and the hashes in that workflow need not match this path-remapped experiment.

A failure is evidence of a reproducibility defect, not permission to normalize or ignore differences. These are development scaffold builds. Real service builds, independent environments, distribution packages, signed provenance and hardware acceptance remain open. No automatic release or live-router mutation is introduced.

The first matrix passed AMD64 but failed all ARM preparations: target-only fetch missed cpufeatures 0.2.17 needed during frozen compilation. Fetch the complete locked inventory before the two offline builds; do not remove --frozen or relax byte comparison.
