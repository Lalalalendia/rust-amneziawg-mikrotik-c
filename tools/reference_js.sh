#!/usr/bin/env bash
# Execute the pinned offline harnesses. Never print generated configurations.
set -euo pipefail

ref="${1:?usage: bash tools/reference_js.sh PATH_TO_REFERENCE PATH_TO_NODE_MODULES}"
modules="$(realpath "${2:?jsdom 26.1.0 node_modules directory required}")"
sha=299ed4f8fea83c85a96f3096c50a36eda74a0e95
[[ "$(git -C "$ref" rev-parse HEAD)" == "$sha" ]] || exit 2
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/src"
git -C "$ref" archive "$sha" | tar -xf - -C "$work/src"
node_bin="$(realpath "$(command -v node)")"
run_node() {
    timeout 90 bwrap --die-with-parent --unshare-pid --clearenv \
        --setenv PATH /runtime:/usr/bin:/bin --setenv HOME /tmp \
        --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 \
        --symlink usr/bin /bin --tmpfs /tmp --tmpfs /etc --dev /dev --proc /proc \
        --ro-bind "$node_bin" /runtime/node --ro-bind "$modules" /node_modules \
        --ro-bind "$work/src" /reference --chdir /reference -- /runtime/node "$@"
}
run_node -e 'if (require("jsdom/package.json").version !== "26.1.0") process.exit(2)'
printf 'path\tstatus\tpassed\tchecks\tskipped_groups\n' > "$work/results"
failed=0
for file in "$work"/src/tests/*.test.js; do
    name="tests/${file##*/}"
    status=0
    run_node "$name" >"$work/log" 2>&1 || status=$?
    if ! awk -v file="$name" -v rc="$status" '
        /^  SKIP  / { skipped++ }
        /^[0-9]+\/[0-9]+ checks passed$/ {
            summaries++
            split($1, counts, "/")
        }
        END {
            passed = rc == 0 && summaries == 1 && counts[1] > 0 && counts[1] == counts[2]
            if (passed)
                printf "%s\tpass\t%d\t%d\t%d\n", file, counts[1], counts[2], skipped
            else
                printf "%s\tfail\t-\t-\t%d\n", file, skipped
            exit !passed
        }
    ' "$work/log" >> "$work/results"; then
        failed=1
    fi
done
test "$(wc -l < "$work/results")" = 21
cat "$work/results"
exit "$failed"
