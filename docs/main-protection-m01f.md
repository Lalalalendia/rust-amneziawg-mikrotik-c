# M01F — main protection acceptance checklist

Repository settings observed on 2026-12-13 before this package: main was unprotected and had no required status checks. This package prepares unique status names and hardens the scanner. It does not change repository protection.

## Required contexts

These jobs have unconditional pull-request triggers in the corresponding workflows. Confirm their actual reported check names on this package's successful run before saving protection.

| Workflow | Expected check context |
|---|---|
| Foundation CI | rust (stable) |
| Foundation CI | rust (1.85.0) |
| Foundation CI | c-reference |
| Repository rules | repository-rules |
| Rust audit | Rust static audit |
| Rust dependency security | Rust dependency audit |
| PERF-STATIC | PERF-STATIC inventory |
| Doppelscan audit | Clone inventory (advisory findings) |

An advisory finding is not automatically a failure; the required scanner jobs enforce successful execution and valid evidence. Do not select path-filtered, scheduled-only or optional benchmark workflows as universally required contexts.

## Administrative acceptance

In repository Settings, configure a branch ruleset or protection rule for main. Require pull requests, successful named checks and up-to-date branches. Prevent force pushes and deletion. Protect policy/workflow changes through explicit review; ensure bypass permissions are understood and intentionally limited. Account access and review requirements must remain compatible with the repository owner's authorized workflow.

Record the effective rule and required contexts, then verify a dedicated disposable PR with an intentional architecture violation is blocked. Do not merge the violation. After correcting it, verify the rule accepts the successful checks. A successful CI run alone is insufficient to close M01F.

This is an administrative checklist, not proof of configured protection. No branch protection was changed by this PR.
