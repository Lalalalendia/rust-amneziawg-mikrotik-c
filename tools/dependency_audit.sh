#!/usr/bin/env bash
# Audit product and standalone developer tools separately.
set -euo pipefail
root="$(pwd)"
out="$root/dependency-evidence"
mkdir -p "$out"
git rev-parse HEAD > "$out/commit.txt"
cargo audit --version > "$out/audit-version.txt"
cargo deny --version > "$out/deny-version.txt"
git ls-files -z -- Cargo.lock '*/Cargo.lock' > "$out/locks.bin"
test -s "$out/locks.bin"
rm -f "$out/composition.json" "$out/product.cdx.json" "$out/repository-audit.cdx.json"
python3 -m unittest discover -s tools -p 'test_dependency_composition.py' -v
python3 -m unittest discover -s tools -p 'test_source_sbom.py' -v
status=0
while IFS= read -r -d '' lock; do
  dir="$(dirname "$lock")"
  name="${dir//\//_}"
  if [[ "$dir" == . ]]; then name=product; fi
  report="$out/$name"
  mkdir -p "$report"
  cp "$lock" "$report/Cargo.lock"
  sha256sum "$lock" > "$report/sha256.txt"
  (
    cd "$dir"
    cargo +1.100.1 metadata --locked --all-features --format-version 1 > "$report/metadata.json" &&
    cmp Cargo.lock "$report/Cargo.lock"
  ) || status=1
  (
    cd "$dir"
    cargo audit --file Cargo.lock --json > "$report/audit.json" 2> "$report/audit.stderr"
  ) || status=1
  (
    cd "$dir"
    cargo deny --locked --all-features --format json --config "$root/deny.toml" check > "$report/deny.stdout" 2> "$report/deny.jsonl"
  ) || status=1
  cat "$report/audit.stderr" "$report/audit.json" "$report/deny.jsonl"
  cmp "$lock" "$report/Cargo.lock" || status=1
done < "$out/locks.bin"
python3 tools/dependency_composition.py --root "$root" --evidence "$out" || status=1
git diff --exit-code HEAD || status=1
if [[ "$status" = 0 ]]; then
  python3 tools/source_sbom.py --evidence "$out" || status=1
fi
exit "$status"
