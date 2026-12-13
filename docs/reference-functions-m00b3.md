# M00B3 — compiler-backed C function census

The census reads the already pinned 17 production C sources/headers in the exact reference file manifest. Each file is independently parsed as a primary C translation unit by Clang with Linux C11 and _GNU_SOURCE. Only top-level FunctionDecl nodes with a body in the primary file are counted; declarations and included definitions are excluded. Verify the source identifier against the original byte offset, use byte-derived physical line numbers, and reject duplicate or unsupported macro-generated definitions. Nothing is executed or linked.

The report contains stable source path/name, physical definition identifier line, internal/external storage classification, inline annotation and broad roadmap ownership. It also records the exact reference commit, compiler version, target, flags and counts per file. Header definitions are scanned separately so they are not counted once per translation unit. Four controls exercise actual compiler extraction from synthetic files, declarations, inactive conditional code, duplicate definitions and invalid locations.

## Boundaries

This is an inventory of active definitions in the CI host configuration, not an exhaustive language-level census of every preprocessor configuration. The Clang version is the installed runner version and is recorded, not independently pinned. Inactive architecture-specific definitions, declarations without bodies, macros, types, function behavior, return/error contracts and call graphs are outside this census. The scanner deliberately fails rather than guessing unsupported source locations. Independent cross-architecture and contract inventories are later work.

The separate CI uploads a TSV and JSON evidence. Exact function counts must come from the successful run; this package does not invent an expected count. M00B remains open pending detailed contract/CLI/error mappings. No product or protocol changes, no new runtime dependencies, and no router execution.
