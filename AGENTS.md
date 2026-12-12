# AWG-RUST engineering rules

- The C fork at 299ed4f8fea83c85a96f3096c50a36eda74a0e95 is immutable reference, not a source of automatically accepted behavior.
- Work by bounded PRs with explicit parity evidence. Never claim RouterOS acceptance from host-only tests.
- Run formatting, Clippy, tests and Repository rules. Do not alter budgets, exemptions, scanner scope or ownership to pass CI; reviewed architecture changes only.
- Follow architecture/rust-policy.toml. Split by responsibility, not arbitrary line counts. Keep dependency direction acyclic.
- No unsafe code in the initial runtime. Linux-specific unsafe later requires an isolated, reviewed boundary and tests.
- Keep secrets out of logs/fixtures. No real router mutations in CI. No automatic production deployment.
- No performance claim without comparable C/Rust measurements. Keep allocation, syscall and buffer costs explicit.
