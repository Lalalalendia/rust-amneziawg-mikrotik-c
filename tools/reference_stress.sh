#!/usr/bin/env bash
# Run the pinned, unmodified C stress suite with disposable hosts and state.
set -euo pipefail

ref="${1:?usage: bash tools/reference_stress.sh PATH_TO_REFERENCE}"
sha=299ed4f8fea83c85a96f3096c50a36eda74a0e95
if [[ "$(git -C "$ref" rev-parse HEAD)" != "$sha" ]]; then
    echo "Expected pinned reference $sha" >&2
    exit 2
fi
command -v bwrap >/dev/null || { echo "bubblewrap required" >&2; exit 2; }
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/src" "$work/builds"
git -C "$ref" archive "$sha" | tar -xf - -C "$work/src"
make -C "$work/src" build VERSION="${sha:0:8}" BUILD_DIR="$work/builds"
cc -g -Wall -Wextra -Werror -std=c11 -D_GNU_SOURCE -pthread \
   "$work/src/src/test_stress.c" "$work/src/src/chacha20.c" -o "$work/stress"
printf 'reference=%s\n' "$sha"
uname -smr
cc --version | head -1
wc -c <"$work/builds/awg-proxy"
sha256sum "$work/builds/awg-proxy" | cut -d' ' -f1
# Only loopback peers are used by the C tests. The host network namespace
# stays available for IPv6 loopback. No host /etc, /tmp or process tree.
timeout 900 bwrap --die-with-parent --unshare-pid --clearenv \
    --setenv PATH /usr/bin:/bin --ro-bind /usr /usr --symlink usr/lib /lib \
    --symlink usr/lib64 /lib64 --symlink usr/bin /bin --tmpfs /etc \
    --tmpfs /tmp --dev /dev --proc /proc --ro-bind "$work/stress" /stress \
    --ro-bind "$work/builds/awg-proxy" /builds/awg-proxy \
    --dir /reference --chdir /reference -- /bin/sh -ec '
        echo "127.0.0.1 localhost" >/etc/hosts
        echo "::1 localhost ip6-localhost" >>/etc/hosts
        echo "hosts: files" >/etc/nsswitch.conf
        echo "multi on" >/etc/host.conf
        exec /stress
    ' 2>&1 | tee "$work/output"
# test.h counts early returns as successes, including permission skips.
if grep -Eiq 'skip(ped|ping)?|[[:space:]]FAIL[[:space:]]' "$work/output" ||
    ! grep -Fxq '32/32 tests passed' "$work/output" ||
    [[ "$(grep -c '^  PASS  ' "$work/output")" != 32 ]]; then
    echo "Incomplete reference stress suite" >&2
    exit 1
fi
manifest="$(dirname -- "$0")/../docs/reference-c-tests.tsv"
awk -F '\t' '$5 == "stress-only" {sub(/^test_/, "", $3); print $3}' "$manifest" | sort >"$work/expected"
awk '$1 == "PASS" {print $2}' "$work/output" | sort >"$work/actual"
diff -u "$work/expected" "$work/actual"
