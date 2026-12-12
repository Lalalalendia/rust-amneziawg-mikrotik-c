# M01C — Doppelscan

The pinned Doppelscan 0.9.0 analyzer is checked against SHA-256 before use. It scans immutable committed Rust snapshots in two independent scopes: product source under src/ and standalone tests under tests/. Inline tests remain in the source scope. Developer tools and dependencies are excluded. Results are advisory: similarity is not semantic equivalence, and intentional independent tests or performance-sensitive repetitions may be justified.

Modes: exact (strict), normalized (renamed identifiers), near (similarity 0.8); minimum 50 tokens. The positive control contains an intentional exact clone. A tool execution, checksum, schema or positive-control failure fails the workflow, while clone counts do not. File-count exclusions are reported explicitly. A green run is not proof of no duplication. Offline read-only analysis is bounded by container resources; the image ID/digest and actual checked-out commit are recorded.

Each run retains reports and input manifests. Review new groups against the previous accepted commit using identical scope and settings. Do not remove independent test assertions, safety checks, or optimized code just to lower the score. Extend the audit when new production directories are introduced. A later policy change is required before making clone findings a merge gate.

Source of methodology: the owner's TOR/Akula Doppelscan experiments; this package has no new runtime dependencies.
