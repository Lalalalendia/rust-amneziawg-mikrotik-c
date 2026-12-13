# M00B2 — pinned source and external harness inventory

The exact reference Git tree has 106 tracked blobs and 2,482,752 bytes. The manifest records every path, mode, blob object ID, size and category. CI independently reconstructs it from the pinned revision using git ls-tree. It detects omissions, additions and mismatched metadata, without pretending that source inventory is execution evidence.

| Category | Files | Bytes |
|---|---:|---:|
| benchmark | 14 | 48778 |
| build-operation | 8 | 38480 |
| c-runtime | 17 | 355767 |
| c-test | 15 | 343351 |
| documentation | 24 | 534480 |
| external-test | 21 | 241568 |
| generator | 1 | 27322 |
| repository | 3 | 2168 |
| web | 3 | 890838 |
| Total | 106 | 2482752 |

The external harness registry covers all 21 files under tests/: 20 standalone Node.js/jsdom harnesses (one generator, nineteen configurator) and one Bash/Docker integration harness. Record a scope, planned roadmap stage, prerequisites, acceptance intent, and explicit not-executed status for each. The source verifier checks the actual jsdom imports, explicit exit handling and Docker/Bash contract. The registry does not assert that comments or names prove behavioral equivalence. Custom assertion helpers run in loops, branches and functions; no count of call sites is reported as a count of passed tests.

Four checker tests cover positive classification and harness verification, missing harnesses, isolation requirements and invalid pass claims. The existing regular C/Rust suites remain separate. No JavaScript dependency installation, shell execution against network devices, changes to real routers, new runtime dependencies, or altered reference files. All external test runs remain separate acceptance tasks. M00B remains partial until the function, CLI, error and script contract mappings are complete.
