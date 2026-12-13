# M13A — Linux target checks

The Linux target smoke workflow builds a locked static musl development
executable and runs a separate test build for each target. It runs on
changes to the workflow, its helper or the main Cargo manifests. Use manual
dispatch on the intended revision before evaluating a new candidate.

| Target | Execution | CPU |
|---|---|---|
| x86_64-unknown-linux-musl | Native Linux | Runner |
| aarch64-unknown-linux-musl | qemu-aarch64 | cortex-a53 |
| armv7-unknown-linux-musleabihf | qemu-arm | cortex-a7 |
| armv5te-unknown-linux-musleabi | qemu-arm | arm926 |

For a local run on Debian or Ubuntu amd64, install binutils, qemu-user
and the selected Rust 1.100.1 target. Run
`bash tools/target_smoke.sh armv5te-unknown-linux-musleabi arm926`
or supply another pair from the table. The native CPU selector is native.

The release ELF must identify the expected processor family, have no
dynamic interpreter or shared library dependency, print the development
version, then refuse normal startup. Library tests run in a separate test
profile. The selected suites exercise both directions on loopback, remote
replacement, session separation, restart state, recovery, address selection,
native message boundaries and wire handling. A timeout is a failure.

Reports contain the checkout revision, compiler, emulator version when used,
ELF inspection, executable size, hash, CLI behavior and test output. The
workflow uploads no binaries or images. The executable still excludes unused
library components after linking. Its size does not predict production size.
QEMU user mode uses the host kernel. Physical hardware, RouterOS container
loading, throughput and long-running acceptance remain unverified.
