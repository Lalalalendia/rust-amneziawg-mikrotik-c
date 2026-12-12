# AWG proxy Rust port

Independent Rust port of [awg-proxy](https://github.com/timbrs/amneziawg-mikrotik-c), MIT licensed. Not affiliated with MikroTik or Amnezia.

**Development only.** No working tunnel, production image or router configuration is provided yet.

The native RouterOS WireGuard interface remains responsible for WireGuard encryption and key management. This repository implements the adapter separately, with the C fork pinned as the behavioral reference. See [migration roadmap](docs/roadmap.md) and [parity matrix](docs/parity.md).

## Development

Rust stable, edition 2024, minimum Rust 1.85. Run:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
```

All functionality starts as NOT IMPLEMENTED until demonstrated by tests. No production deployment until reference interoperability, resource benchmarks and physical RouterOS acceptance pass.
