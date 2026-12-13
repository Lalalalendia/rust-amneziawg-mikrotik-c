# Repository rules

Derived from the owner's public [FUUL policy and AST scanner](https://github.com/Lalalalendia/fuul/tree/139cc8bddb2b026ee24665eb2d7f9890101e1bb9/rust/tools/repository-audit) and TOR file-size rules. AWG starts with zero architecture debt; no allowlist or editable grandfathered baseline.

| Metric | Warning | Blocking (strictly greater than) |
|---|---:|---:|
| Production file (formatted physical lines) | 400 | 600 |
| Standalone tests/benchmarks/examples/tool files | 800 | 1000 |
| Production function/method span | 60 | 100 |
| File-module fan-out | 5 | 8 |
| Fan-in | 10 | none |
| Complexity (1 + branches, guards, loops, try, logical operators) | 10 | 20 |
| Distinct external direct dependencies, all targets/kinds | 15 | 20 |
| Explicit public functions/methods/reexports | 30 | none |

Every cycle edge, forbidden ownership edge, unregistered root module, wildcard production import, and local dependency to an unregistered crate blocks. Inline cfg(test) bodies are ignored for AST metrics but included in physical production file size.

The separate scanner is a developer-only package, with pinned versions and lockfile, not a runtime dependency. File-module dependency analysis uses explicit syntax, longest module prefixes, grouped imports, reexports and explicit macro paths. It is not compiler name resolution; arbitrary alias/reexport chains, macro expansion, custom path attributes and method dispatch require separate review. Standard single-package layout only; adding a workspace requires extending the audited inventory before use. Formatting is checked separately using pinned rustfmt. Tests exercise genuine AST scanner output and threshold boundaries. Branch protection must be separately configured in GitHub; a workflow alone cannot force merge requirements.

Further M01 packages: Doppelscan inventory (advisory), RustSec/static audit, PERF-STATIC and measured resource budget, fuzz targets when input parsers exist. No production transport is provided by this package.

## M01F: required merge checks

The inventory rejects explicit custom test, benchmark and example targets and nonstandard build-script locations until reviewed inventory support is implemented. Source-directory symlinks, symlink entries and symlink build scripts (including broken ones) are rejected. The compiler scanner remains syntax based; this does not establish complete macro expansion or arbitrary alias resolution. Exact warning and blocking boundaries are exercised independently for function span, complexity, fan-out and dependency count.

Configure main protection only after observing the new check names on a successful run. Required contexts must be unique; the static and dependency audit jobs now have distinct display names. See [main protection checklist](main-protection-m01f.md). Repository rules cannot themselves prove that GitHub blocks a merge.

### Production source identity controls (M01F2)

The AST gate rejects direct custom module path attributes, including paths nested in conditional attributes, and direct source include macro invocations in production files. This scan includes inline test-only items and syntactically present inactive conditional branches. Ordinary data includes remain allowed. Standalone test, benchmark and example files retain their existing module layout policy; this package does not validate their custom paths. Arbitrary macro expansions, renamed macros and compiler-generated sources are not resolved. Three scanner unit tests and two gate controls exercise the new checks. This is a conservative structural restriction requiring separate review before introducing alternate production source layouts, not proof of compiler-complete inventory. Branch protection remains a separate administrative acceptance requirement.
