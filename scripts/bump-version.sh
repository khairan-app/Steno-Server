#!/bin/sh
# shellcheck disable=SC2016 # the programs given to awk are not for the shell to expand
# The version is [workspace.package] of Cargo.toml. It is copied into Cargo.lock (the crates of
# this repository) and into the web application's package.json and package-lock.json (its list of
# components names them by it).
#
#   scripts/bump-version.sh 0.2.0     # changes it everywhere
#   scripts/bump-version.sh --check   # says whether every copy agrees (CI)
#
# No tool and no network: `cargo build --locked` and `npm ci` check the lock files afterwards.
set -eu

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

cd "$(dirname "$0")/.."

current() {
    awk '/^\[/ { in_section = ($0 == "[workspace.package]") }
         in_section && /^version = "/ { split($0, q, "\""); print q[2]; exit }' Cargo.toml
}

# The copies, one per line: "<file> <version>". A version follows the line that names the package.
copies() {
    awk '/^name = "khairan-server(-[a-z]+)?"$/ { getline; split($0, q, "\""); print FILENAME " " q[2] }' Cargo.lock
    for f in web/package.json web/package-lock.json; do
        awk '/"name": "khairan-server-web",?$/ { getline; if ($1 == "\"version\":") { split($0, q, "\""); print FILENAME " " q[4] } else print FILENAME " none" }' "$f"
    done
}

check() {
    version=$(current)
    [ -n "$version" ] || fail "no version in [workspace.package] of Cargo.toml."
    found=$(copies)
    # Three crates in Cargo.lock, package.json once, package-lock.json twice.
    [ "$(printf '%s\n' "$found" | wc -l | tr -d ' ')" -ge 6 ] \
        || fail "a copy of the version is missing (Cargo.lock, web/package.json, web/package-lock.json)."
    wrong=$(printf '%s\n' "$found" | awk -v v="$version" '$2 != v')
    [ -z "$wrong" ] || fail "these disagree with Cargo.toml ($version), run scripts/bump-version.sh:
$wrong"
    # A version written beside a path dependency would be one more copy.
    if grep -n 'khairan-server[a-z-]* = {.*version *=' crates/*/Cargo.toml; then
        fail "a dependency between the crates names a version: leave the path alone."
    fi
}

# rewrite FILE PROGRAM: in place, keeping the file's mode.
rewrite() {
    awk -v old="$old" -v new="$new" "$2" "$1" >"$1.tmp"
    cat "$1.tmp" >"$1"
    rm "$1.tmp"
}

[ $# = 1 ] || fail "usage: scripts/bump-version.sh X.Y.Z | --check"
if [ "$1" = --check ]; then
    check
    printf 'Version %s, the same everywhere.\n' "$(current)"
    exit 0
fi
new=$1
printf '%s\n' "$new" | grep -Eq '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$' \
    || fail "invalid version: $new (expected X.Y.Z)"
check
old=$(current)

rewrite Cargo.toml '/^\[/ { in_section = ($0 == "[workspace.package]") }
    in_section && $0 == "version = \"" old "\"" { $0 = "version = \"" new "\"" }
    { print }'
rewrite Cargo.lock '{ if (named && $0 == "version = \"" old "\"") $0 = "version = \"" new "\""
    named = ($0 ~ /^name = "khairan-server(-[a-z]+)?"$/); print }'
for f in web/package.json web/package-lock.json; do
    rewrite "$f" '{ if (named && $1 == "\"version\":") sub("\"" old "\"", "\"" new "\"")
        named = ($0 ~ /"name": "khairan-server-web",?$/); print }'
done

check
printf 'Version %s -> %s. Review, then commit: git commit -am "Version %s"\n' "$old" "$new" "$new"
