#!/usr/bin/env bash
set -euo pipefail
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
root="$RUNNER_TEMP/awg-perf-work"
report="$RUNNER_TEMP/awg-perf-report"
mkdir -p "$root"/{snapshot,bin,rules,positive,negative} "$report"
printf '%s\n' "$GITHUB_SHA" > "$report/commit.txt"
git archive "$GITHUB_SHA" src | tar -x -C "$root/snapshot"
find "$root/snapshot" -type l -delete
find "$root/snapshot" -type f ! -name '*.rs' -delete
(cd "$root/snapshot" && find src -type f -name '*.rs' -print0 | sort -z | xargs -0 -r sha256sum) > "$report/input.sha256"
test -s "$report/input.sha256"
for file in rules.yml positive.rs negative.rs; do
  case "$file" in
    rules.yml) dest=rules ;;
    positive.rs) dest=positive ;;
    negative.rs) dest=negative ;;
  esac
  git show "$GITHUB_SHA:tools/perf_static/$file" > "$root/$dest/$file"
done
sha256sum "$root/rules/rules.yml" "$root/positive/positive.rs" "$root/negative/negative.rs" > "$report/controls.sha256"
version=0.51.3
sha=22803eb0c5bf83164fb7fd76d4721d355ecf0c8466ef47342c1ec7d80897ca47
curl --fail --silent --show-error --location --retry 3 "https://github.com/ast-grep/ast-grep/releases/download/$version/app-x86_64-unknown-linux-gnu.zip" -o "$root/tool.zip"
printf '%s  %s\n' "$sha" "$root/tool.zip" | sha256sum -c -
python3 - "$root" <<'PY'
import sys
import zipfile
from pathlib import Path
root = Path(sys.argv[1])
with zipfile.ZipFile(root / "tool.zip") as archive:
    names = [name for name in archive.namelist()
             if name.rsplit("/", 1)[-1] in {"ast-grep", "sg"}]
    if not names:
        raise SystemExit("No ast-grep executable")
    name = next((name for name in names if name.endswith("ast-grep")), names[0])
    target = root / "bin" / "ast-grep"
    target.write_bytes(archive.read(name))
    target.chmod(0o755)
PY
docker pull ubuntu:24.04
docker image inspect ubuntu:24.04 --format '{{.Id}} {{json .RepoDigests}}' > "$report/container-image.txt"
scan() {
  local label="$1" source="$2"
  shift 2
  local name="awg-perf-${GITHUB_RUN_ID}-${GITHUB_RUN_ATTEMPT}-$label" rc=0
  timeout --kill-after=10s 120s docker run --name "$name" --network none --read-only \
    --cap-drop ALL --security-opt no-new-privileges --pids-limit 128 --cpus 2 --memory 2g \
    --user "$(id -u):$(id -g)" --tmpfs /tmp:rw,nosuid,nodev,size=64m \
    -e HOME=/tmp -v "$source:/src:ro" -v "$root/bin:/tools:ro" \
    -v "$root/rules:/rules:ro" -w /src --entrypoint /tools/ast-grep ubuntu:24.04 "$@" \
    > "$report/$label.stdout" 2> "$report/$label.stderr" || rc=$?
  docker rm -f "$name" >/dev/null 2>&1 || true
  printf '%s exit=%s\n' "$label" "$rc" | tee -a "$report/status.txt"
  if [[ "$rc" != 0 ]]; then
    cat "$report/$label.stderr" >&2
    return 1
  fi
}
scan version "$root/snapshot" --version
for label in positive negative snapshot; do
  scan "$label" "$root/$label" scan --rule /rules/rules.yml --json=compact --inspect summary --threads 2 /src
done
(cd "$root/snapshot" && sha256sum -c "$report/input.sha256")
sha256sum -c "$report/controls.sha256"
python3 tools/perf_static/validate.py "$report"
