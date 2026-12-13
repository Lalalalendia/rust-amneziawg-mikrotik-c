# M10A — offline generator inventory

[350 source entries](generator-inventory.tsv) cover the option table in
tools/awg-gen.js and both pages in the frozen 299ed4f8 tree. Line numbers
refer to the source file in the first column. CLI rows show the parser's
allowed modes, argument type, aliases, repeatability and restrictions on
scenario or network type. The parser can accept a flag whose control has
no effect in a particular mode. The table records declarations only.

| Source | Selectable deployment modes | Inventory |
|---|---|---|
| awg-gen.js | container, standalone, warp, server | 39 offered options, 4 hidden options, 12 named output blocks |
| conf3.0.html | container, standalone, warp, server | 61 form controls, 41 select options, 24 service or exclusion choices, 35 configuration fields and 9 environment mappings |
| configurator.html | container, standalone, site-to-site, server | 44 form controls, 33 select options, 24 service or exclusion choices, 24 configuration fields |

The CLI loads conf3.0.html. The older page is a separate input for migration
review. Its site-to-site radio is active. The newer page comments that radio
out and retains dormant controls. Four CLI options and the four side-specific
output blocks belong to this hidden mode. Keep them distinct from server
mode, which is still available. The new page adds warp, accepts a comment
carrying AllowedPorts and supplies defaults for nine previously required
interface fields.

The markup column records declared values, selected and checked attributes.
JavaScript may change these on load. The service and exclusion lists are
read separately from their declarations. Dropdown entries refer to their
parent control. The CLI writes successful output to stdout and errors to
stderr. The exit codes are 0 for output or help, 1 for refused generation
and 2 for usage. Dynamic output equivalence, localization, input validation
and a Rust implementation are separate acceptance steps.

Run `python3 tools/check_generator_inventory.py --reference PATH_TO_REFERENCE`
to compare with the committed register. The checker reads the three pinned Git
blobs. CI also runs four controls covering comments, select associations,
unidentified controls and an absent option table.

## JavaScript reference results on 13 December 2026

[Individual results](reference-js-results.tsv) for Node 24.24.0 and jsdom
26.1.0 on Linux. All 20 harnesses ran against the complete exported Git
tree. 18 completed successfully with 870 reported checks, including 156
for the CLI. Seven site-to-site groups reported skips. These are groups,
so the number of unexecuted assertions is unknown. Two other processes
failed before their summaries. Their partial counts are excluded.

| Harness | First failure on the frozen tree | Unchanged harness on 303a15e4 |
|---|---|---|
| conf3.0-perfcheck.test.js | Startup requires the removed perfMode function | 34/34 |
| conf3.0-warp.test.js | The hiddenRows assertion dereferences a missing perf-row element | 114/114, one skipped group |

[Commit 50ba1d9](https://github.com/Lalalalendia/amneziawg-mikrotik-c/commit/50ba1d9dc841fd3c7638b815d671b4a6a005fbb6)
removed both declarations from the new page. Their absence was reproduced
at 299ed4f8. The two test files have identical Git blob IDs on the frozen
revision and [the parent of that change](https://github.com/Lalalalendia/amneziawg-mikrotik-c/tree/303a15e4dfde4e02e763744ebc3626f26764b61e).
The earlier results explain the failures and cannot count toward acceptance
of the current tree. Keep the two failing results visible. For M11, test
the current WARP controls and read-only diagnostics independently before
deciding which historical expectations still apply.

## Reproduction

Run these commands from the Rust checkout with a trusted Debian amd64
test host, merged /usr, bubblewrap, Node 24.24.0, npm and GNU tools.
Dependency installation requires a registry. The test runner exports the
full pinned Git tree read-only, provides private temporary storage and
runs the offline jsdom harnesses. It shares the host network namespace.
No generated script is executed on RouterOS.

```sh
deps=$(mktemp -d)
npm install --prefix "$deps" --ignore-scripts --no-fund --no-audit --save-exact jsdom@26.1.0
bash tools/reference_js.sh PATH_TO_REFERENCE "$deps/node_modules"
```

The runner prints counts only and exits nonzero if any process fails.
The TSV from this revision therefore accompanies exit status 1. This is a
separate diagnostic run. The regular CI check verifies the inventory.
The earlier external harness census records its original unexecuted state.
The Docker and iptables integration harness remains outside this run.
