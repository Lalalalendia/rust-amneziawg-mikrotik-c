#!/usr/bin/env bash
# Host-only target evidence. Never publish an executable or a router image.
set -euo pipefail

target="${1:?target triple}"
cpu="${2:?CPU model}"
runner=()
case "$target:$cpu" in
    x86_64-unknown-linux-musl:native) machine='Advanced Micro Devices X86-64' ;;
    aarch64-unknown-linux-musl:cortex-a53) machine=AArch64; runner=(qemu-aarch64 -cpu "$cpu") ;;
    armv7-unknown-linux-musleabihf:cortex-a7|armv5te-unknown-linux-musleabi:arm926)
        machine=ARM; runner=(qemu-arm -cpu "$cpu") ;;
    *) echo "Unsupported target and CPU combination" >&2; exit 2 ;;
esac
mkdir -p target-evidence
rm -f target-evidence/build-manifest.json
temporary=$(mktemp -d)
trap 'rm -rf "$temporary"' EXIT
python3 -m unittest discover -s tools -p 'test_target_build_evidence.py' -v
key="${target^^}"
key="${key//-/_}"
export "CARGO_TARGET_${key}_LINKER=rust-lld"
if (( ${#runner[@]} )); then
    export "CARGO_TARGET_${key}_RUNNER=${runner[*]}"
    "${runner[0]}" --version >target-evidence/qemu.txt
fi
git rev-parse HEAD >target-evidence/revision
rustc +1.100.1 -Vv >target-evidence/compiler
printf '%s %s\n' "$target" "$cpu" >target-evidence/platform
cargo +1.100.1 metadata --locked --filter-platform "$target" --format-version 1 >"$temporary/metadata.json"
cargo +1.100.1 build --locked --release --target "$target" --bin awg-proxy \
    --message-format=json-render-diagnostics >"$temporary/build.jsonl"
binary="target/$target/release/awg-proxy"
readelf -h -l -d -A "$binary" >target-evidence/elf.txt
grep -Eq "Machine:[[:space:]]+$machine[[:space:]]*$" target-evidence/elf.txt
if grep -Eq 'INTERP|NEEDED' target-evidence/elf.txt; then
    echo "Unexpected interpreter or dynamic dependency" >&2
    exit 1
fi
wc -c <"$binary" | tee target-evidence/bytes
sha256sum "$binary" | tee target-evidence/sha256
timeout 15 "${runner[@]}" "$binary" --version | tee target-evidence/version
grep -Fq 'development scaffold' target-evidence/version
status=0
timeout 15 "${runner[@]}" "$binary" >target-evidence/stdout 2>target-evidence/stderr || status=$?
test "$status" = 1
test ! -s target-evidence/stdout
grep -Fxq 'AWG runtime not implemented; refusing to start' target-evidence/stderr
timeout 420 cargo +1.100.1 test --locked --target "$target" \
    --lib --test fixed_adapter --test udp_bridge --test session_routing \
    --test restart_state --test recovery_policy --test dns_selection \
    --test native_adversarial --example wire_parity -- --test-threads=1 \
    | tee target-evidence/tests.txt
test "$(grep -c '^test result: ok.' target-evidence/tests.txt)" = 9
python3 tools/target_build_evidence.py --root . --evidence target-evidence \
    --temporary "$temporary" --target "$target" --cpu "$cpu"
