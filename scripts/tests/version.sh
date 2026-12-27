#!/bin/sh
# The copies of the version agree, and bump-version.sh changes all of them.
set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }

sh "$root/scripts/bump-version.sh" --check

# On a copy of the files that hold it.
(cd "$root" && tar -cf - Cargo.toml Cargo.lock crates/*/Cargo.toml web/package.json web/package-lock.json scripts/bump-version.sh) \
    | (cd "$work" && tar -xf -)
sh "$work/scripts/bump-version.sh" 9.8.7 >/dev/null
sh "$work/scripts/bump-version.sh" --check | grep -qF 'Version 9.8.7,' || fail "the bump did not reach every copy"
# Only those lines changed: two in package-lock.json, three in Cargo.lock.
[ "$(diff "$root/web/package-lock.json" "$work/web/package-lock.json" | grep -c '^>')" = 2 ] || fail "package-lock.json: other lines changed"
[ "$(diff "$root/Cargo.lock" "$work/Cargo.lock" | grep -c '^>')" = 3 ] || fail "Cargo.lock: other lines changed"

sed 's/"version": "9.8.7"/"version": "9.8.6"/' "$work/web/package.json" >"$work/p" && cp "$work/p" "$work/web/package.json"
if sh "$work/scripts/bump-version.sh" --check >/dev/null 2>&1; then fail "a copy that disagrees went unseen"; fi
for bad in 1.0 v1.0.0 1.0.0-rc1 01.0.0; do
    if sh "$work/scripts/bump-version.sh" "$bad" >/dev/null 2>&1; then fail "$bad was accepted"; fi
done

echo "version: ok"
