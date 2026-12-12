# Migration roadmap

Reference: https://github.com/Lalalalendia/amneziawg-mikrotik-c/tree/299ed4f8fea83c85a96f3096c50a36eda74a0e95
Upstream: https://github.com/timbrs/amneziawg-mikrotik-c
Keep the C fork unchanged as a reference. No feature is accepted merely because a Rust implementation compiles.

| Stage | Deliverable | Acceptance |
|---|---|---|
| M00 | Pinned reference and inventory | Every reference subsystem mapped |
| M01 | Cargo, CI and fail-closed scaffold | Format, lint, test, reference tests |
| M02 | Configuration contracts | Valid/invalid/default inputs compared with C |
| M03 | Primitive library selection | Known-answer vectors and API review |
| M04 | Protocol compatibility | Reference fixtures, malformed-input tests, interop |
| M05 | UDP transport abstraction | Local loopback tests, bounded resources |
| M06 | Session lifecycle | Reference state-transition tests |
| M07 | DNS and address handling | IPv4/IPv6, resolution and failure fixtures |
| M08 | Recovery and fallback lifecycle | Deterministic interruption/restart tests |
| M09 | Linux packet I/O optimizations | Measured performance, isolated reviewed unsafe if required |
| M10 | Configuration generator | Offline golden outputs, no unexpected router mutations |
| M11 | Web interface | Offline UI and CLI semantic parity |
| M12 | Integration and fuzz testing | Recorded corpus and bounded execution |
| M13 | Packaging | AMD64, ARM64, ARMv7, ARMv5 feasibility and OCI/classic format verification |
| M14 | Comparative benchmark | Identical workload, throughput, loss, CPU, RSS, latency and binary size |
| M15 | Physical RouterOS acceptance | Real-device interop and 72h soak; manual gate |

Architecture: start with a single crate, split modules when their contracts exist. No fake production modules. Safe Rust by default; changing the unsafe policy requires a separate reviewed decision. Keep external dependencies minimal and lock them. Never log secrets. No automatic live-router mutation in CI.

Performance acceptance is a target, not a claim. Compare with the pinned C build under identical hardware, load, MTU and settings. Track binary/image size separately from RSS. Do not mark ARMv5 supported until a compatible toolchain and real-device runtime have been demonstrated.
