# M04D1 — buffer reuse isolation and structural stress checks

Add an explicit reset of all borrowed initialized storage with zeroize (already a product dependency), then move the active range to an empty window at a checked offset. The existing active-size limit is unchanged. An invalid offset leaves the backing storage and range untouched. Ordinary trims still do not erase bytes; callers must opt into reset before handing storage to another consumer. Clearing the supplied slice is not a guarantee of clearing copies elsewhere, allocator pages, kernel buffers or prior compiler temporaries.

The scope is generic storage only, not a network pool or protocol transformation. A future pool must define ownership transfer, invocation of reset, allocation ceilings and resource measurements. Clearing the full capacity costs linear work in the backing length; do not claim a throughput gain without measuring reuse policy on actual consumers.

## Checks

- Four explicit reset tests, including inactive/trimmed bytes, invalid offset, zero-length storage and reusing a cleared slice.
- One independent storage-model test over 256 deterministic edit sequences of 256 operations each (65,536 transitions), covering successful/failed growth, trims, reset and replacement. Inspect active bytes and layout after every edit and the full backing bytes at the end of each sequence. This is bounded deterministic stress, not fuzzing.
- Three native structural parser tests covering 3,060 high-type-byte mutations, 64 alignment/metadata combinations and 6,004 caller-limit cases.
- No new dependencies, product unsafe, external traffic or actual router configuration. Existing M04A tests remain unchanged.

This is an early M04D safety slice, not closure of M04D. M04A's native model and buffer tests are separately accepted by their own PRs. Runtime remains unavailable.
