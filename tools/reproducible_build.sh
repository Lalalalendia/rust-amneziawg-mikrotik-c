#!/usr/bin/env bash
# Compare two clean development builds. Never upload or deploy executables.
set -euo pipefail

target="${1:?target triple}"
case "$target" in
    x86_64-unknown-linux-musl|aarch64-unknown-linux-musl|armv7-unknown-linux-musleabihf|armv5te-unknown-linux-musleabi) ;;
    *) echo "Unsupported target" >&2; exit 2 ;;
esac
root="$(git rev-parse --show-toplevel)"
cd "$root"
revision="$(git rev-parse HEAD)"
epoch="$(git show -s --format=%ct "$revision")"
out="$root/reproducibility-evidence"
mkdir -p "$out"
rm -f "$out/result" "$out/build-a.sha256" "$out/build-b.sha256" "$out/build-a.bytes" "$out/build-b.bytes"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
printf '%s\n' "$revision" >"$out/revision"
printf '%s\n' "$target" >"$out/target"
printf '%s\n' "$epoch" >"$out/source-date-epoch"
rustc +1.100.1 -Vv >"$out/compiler"
cargo +1.100.1 -V >"$out/cargo"
uname -sm >"$out/host"
key="${target^^}"
key="${key//-/_}"

# Share only the registry/toolchain on this host. Compilation outputs and
# checkout paths are independent, and neither build can fetch from the network.
cargo +1.100.1 fetch --locked --target "$target"
for label in a b; do
    source="$tmp/source-$label"
    build="$tmp/build-$label"
    mkdir "$source" "$build"
    git archive "$revision" | tar -xf - -C "$source"
    (
        cd "$source"
        env -u CARGO_ENCODED_RUSTFLAGS -u RUSTC_WRAPPER -u RUSTC_WORKSPACE_WRAPPER \
            CARGO_TARGET_DIR="$build" CARGO_INCREMENTAL=0 SOURCE_DATE_EPOCH="$epoch" \
            "CARGO_TARGET_${key}_LINKER=rust-lld" \
            RUSTFLAGS="--remap-path-prefix=$source=/source --remap-path-prefix=$build=/build" \
            cargo +1.100.1 build --frozen --release --target "$target" --bin awg-proxy
    ) >"$out/build-$label.log" 2>&1 || { cat "$out/build-$label.log"; exit 1; }
    binary="$build/$target/release/awg-proxy"
    test -s "$binary"
    cmp "$source/Cargo.lock" "$root/Cargo.lock"
    cmp "$source/Cargo.toml" "$root/Cargo.toml"
    readelf -h -l -d -A "$binary" >"$out/build-$label.elf"
    if grep -Eq 'INTERP|NEEDED' "$out/build-$label.elf"; then
        echo "Unexpected interpreter or dynamic dependency" >&2
        exit 1
    fi
    sha256sum "$binary" | cut -d ' ' -f 1 >"$out/build-$label.sha256"
    wc -c <"$binary" >"$out/build-$label.bytes"
done
a="$tmp/build-a/$target/release/awg-proxy"
b="$tmp/build-b/$target/release/awg-proxy"
if ! cmp -s "$a" "$b"; then
    printf '%s\n' "different" >"$out/result"
    cat "$out"/build-*.sha256
    exit 1
fi
cmp "$out/build-a.sha256" "$out/build-b.sha256"
cmp "$out/build-a.bytes" "$out/build-b.bytes"

# Prove the comparison detects a changed byte stream.
cp "$b" "$tmp/negative"
printf '\001' >>"$tmp/negative"
negative_status=0
cmp -s "$a" "$tmp/negative" || negative_status=$?
test "$negative_status" = 1
printf '%s\n' "negative-control-rejected" >"$out/negative-control"
printf '%s\n' "identical" >"$out/result"
printf 'Two isolated output trees, %s: identical SHA-256 %s\n' "$target" "$(cat "$out/build-a.sha256")"
