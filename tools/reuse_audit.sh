#!/usr/bin/env bash
# No product dependencies. Inspect committed Rust only, separately by scope.
set -euo pipefail
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
work="$RUNNER_TEMP/awg-reuse-work"
report="$RUNNER_TEMP/awg-reuse-report"
mkdir -p "$work"/{snapshot,bin,fixture} "$report"
printf '%s\n' "$GITHUB_SHA" > "$report/commit.txt"
git archive "$GITHUB_SHA" src tests | tar -x -C "$work/snapshot"
find "$work/snapshot" -type l -delete
find "$work/snapshot" -type f ! -name '*.rs' -delete
for scope in src tests; do
  (cd "$work/snapshot/$scope" && find . -type f -name '*.rs' -print0 | sort -z | xargs -0 -r sha256sum) > "$report/$scope.sha256"
  test -s "$report/$scope.sha256"
done

url=https://github.com/CMaintz/doppelscan/releases/download/v0.9.0/doppelscan-v0.9.0-x86_64-unknown-linux-gnu.tar.gz
sha=e5d5abd63abfb74dddfc52d60d58144f402218aa49b3b6b6e610d1e3171f355f
curl --fail --silent --show-error --location --retry 3 "$url" -o "$work/tool.tar.gz"
printf '%s  %s\n' "$sha" "$work/tool.tar.gz" | sha256sum -c -
mkdir "$work/unpack"
tar -xzf "$work/tool.tar.gz" -C "$work/unpack"
executable="$(find "$work/unpack" -type f -name doppelscan -print -quit)"
test -n "$executable"
install -m 0755 "$executable" "$work/bin/doppelscan"
docker pull ubuntu:24.04
docker image inspect ubuntu:24.04 --format '{{.Id}} {{json .RepoDigests}}' > "$report/container-image.txt"

# Positive control: an intentional exact clone, outside product/test source.
cat > "$work/fixture/a.rs" <<'RS'
pub fn repeated(input: &[u32]) -> u32 {
    let mut total = 0u32;
    for value in input {
        let scaled = value.wrapping_mul(3);
        if scaled > 7 {
            total = total.wrapping_add(scaled);
        } else {
            total = total.wrapping_sub(scaled);
        }
        let mixed = total.rotate_left(5) ^ scaled;
        if mixed & 1 == 0 {
            total = mixed.wrapping_add(11);
        } else {
            total = mixed.rotate_right(3);
        }
    }
    total
}
RS
cp "$work/fixture/a.rs" "$work/fixture/b.rs"

scan() {
  local root="$1" label="$2"
  shift 2
  local name="awg-reuse-${GITHUB_RUN_ID}-${GITHUB_RUN_ATTEMPT}-$label"
  local status=0
  timeout --kill-after=10s 120s docker run --name "$name" --network none --read-only \
    --cap-drop ALL --security-opt no-new-privileges --pids-limit 128 --cpus 2 --memory 2g \
    --user "$(id -u):$(id -g)" --tmpfs /tmp:rw,nosuid,nodev,size=64m \
    -e HOME=/tmp -v "$root:/src:ro" -v "$work/bin:/tools:ro" -w /src \
    ubuntu:24.04 /tools/doppelscan "$@" \
    > "$report/$label.stdout" 2> "$report/$label.stderr" || status=$?
  docker rm -f "$name" >/dev/null 2>&1 || true
  printf '%s exit=%s\n' "$label" "$status" | tee -a "$report/status.txt"
  test "$status" -eq 0
}

scan "$work/fixture" version --version
scan "$work/fixture" positive --format json --limit 0 --only rust --min-tokens 50 --strict
for scope in src tests; do
  scan "$work/snapshot/$scope" "$scope-exact" --format json --limit 0 --only rust --min-tokens 50 --strict
  scan "$work/snapshot/$scope" "$scope-normalized" --format json --limit 0 --only rust --min-tokens 50
  scan "$work/snapshot/$scope" "$scope-near" near --format json --limit 0 --only rust --min-tokens 50 --similarity 0.8
done
python3 tools/validate_reuse_report.py "$report"
