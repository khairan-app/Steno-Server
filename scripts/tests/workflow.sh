#!/bin/sh
# What .github/workflows/release.yml must keep to: it publishes and pushes nothing, the jobs that
# run code of dependencies cannot write, the job that writes builds nothing, and every action is
# pinned by its digest.
set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
release=$root/.github/workflows/release.yml
fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

# The lines of one job, without comments.
job() { awk -v job="  $1:" '$0 == job { on = 1; next } on && /^  [a-z]/ { on = 0 } on && !/^ *#/' "$release"; }

for f in "$root"/.github/workflows/*.yml; do
    if grep -E '^[[:space:]]*(- )?uses:' "$f" | grep -Evq '@[0-9a-f]{40}( |$)'; then fail "$f: an action not pinned by its digest"; fi
done

code=$(grep -v '^ *#' "$release")
for forbidden in 'docker push' 'docker login' '--push' 'push-to-registry: true' 'gh release edit' '--draft=false' 'packages: write' 'docker://ghcr.io' 'secrets.'; do
    if printf '%s\n' "$code" | grep -qF -- "$forbidden"; then fail "release.yml holds: $forbidden"; fi
done
printf '%s\n' "$code" | grep -F 'gh release create' | grep -q -- '--draft' || fail "a release is created that is not a draft"

# The token reads by default, and only `attach` asks for more.
printf '%s\n' "$code" | awk '/^permissions:/ { getline; if ($0 != "  contents: read") exit 1; found = 1 } END { exit !found }' \
    || fail "the workflow's permissions are not contents: read"
for name in check build reproducible image service trial; do
    body=$(job "$name")
    [ -n "$body" ] || fail "no job $name"
    if printf '%s\n' "$body" | grep -Eq ': write|github\.token'; then fail "$name can write or holds the token"; fi
done
body=$(job attach)
for forbidden in 'actions/checkout@' 'cargo ' 'npm ' 'docker ' 'scripts/release/' 'make '; do
    if printf '%s\n' "$body" | grep -qF -- "$forbidden"; then fail "the job that writes builds or checks out: $forbidden"; fi
done
[ "$(printf '%s\n' "$code" | grep -c ': write')" = 3 ] || fail "another job asks to write"
# No cache in what builds a release.
if printf '%s\n' "$code" | grep -Eq 'rust-cache|actions/cache|^ *cache: '; then fail "a release is built from a cache"; fi

echo "workflow: ok"
