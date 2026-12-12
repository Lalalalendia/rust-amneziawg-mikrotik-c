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
