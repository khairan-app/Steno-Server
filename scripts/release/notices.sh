#!/bin/sh
# The licences of what is linked into the binary of TARGET, which have to travel with it: the
# crates, the C library (musl), the Rust standard library and the code of the web pages.
#
#   scripts/release/notices.sh TARGET OUTFILE
#
# Needs cargo, jq and the web application's packages (`npm ci` in web/). On a musl target, the
# copyright file of the system's musl package (MUSL_COPYRIGHT to read another one).
set -eu

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

target=${1:?usage: scripts/release/notices.sh TARGET OUTFILE}
out=${2:?usage: scripts/release/notices.sh TARGET OUTFILE}
case "$out" in /*) ;; *) out="$(pwd)/$out" ;; esac
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cargo metadata --locked --format-version 1 --filter-platform "$target" >"$work/metadata.json"
cargo tree --locked --package khairan-server --target "$target" --edges normal --prefix none --format '{p}' \
    | awk '$1 !~ /^khairan-server/ { sub(/^v/, "", $2); print $1 " " $2 }' | LC_ALL=C sort -u >"$work/linked"
[ -s "$work/linked" ] || fail "cargo tree names no crate."

# The licence files at the root of a folder.
texts() {
    found=1
    for f in "$1"/LICEN[CS]E* "$1"/COPYING* "$1"/COPYRIGHT* "$1"/NOTICE*; do
        [ -f "$f" ] || continue
        printf '\n--- %s ---\n\n' "$(basename "$f")"
        cat "$f"
        found=0
    done
    return "$found"
}

# A crate taken from git may keep its licence at the root of its repository, not in its folder:
# the licence files of the checkout that holds the folder.
repository_texts() {
    d=$1
    while [ "$d" != / ] && [ ! -e "$d/.git" ]; do d=$(dirname "$d"); done
    found=1
    for f in "$d"/LICEN[CS]E* "$d"/COPYING* "$d"/COPYRIGHT*; do
        [ -f "$f" ] || continue
        printf '\n--- %s, at the root of its repository ---\n\n' "$(basename "$f")"
        cat "$f"
        found=0
    done
    return "$found"
}

section() { printf '\n================================================================================\n%s\n================================================================================\n' "$1"; }

{
    echo "What khairan-server is made of, besides its own code (LICENSE), with the licences of each part."
    echo "The Rust standard library (Copyright The Rust Project contributors) is linked in too, under"
    echo "the MIT or Apache 2.0 licence, whose texts are below with those of the crates."

    while read -r name version; do
        line=$(jq -r --arg n "$name" --arg v "$version" \
            '.packages[] | select(.name == $n and .version == $v) | "\(.license // "see its files")\t\(.manifest_path)\t\(.source // "")"' "$work/metadata.json")
        [ -n "$line" ] || fail "cargo metadata does not know $name $version."
        folder=$(dirname "$(printf '%s\n' "$line" | cut -f2)")
        section "$name $version ($(printf '%s\n' "$line" | cut -f1))"
        if ! texts "$folder"; then
            case "$(printf '%s\n' "$line" | cut -f3)" in
                git+*) repository_texts "$folder" || fail "$name $version, taken from git, without a licence file." ;;
                *) echo "(The crate ships no licence file: the licence named above applies.)" ;;
            esac
        fi
        # AWS-LC is inside its crate, with a licence of its own; SQLite is in the public domain.
        if [ -d "$folder/aws-lc" ]; then section "AWS-LC (in $name $version)"; texts "$folder/aws-lc" || fail "AWS-LC without a licence file."; fi
    done <"$work/linked"

    section "SQLite (in libsqlite3-sys)"
    echo "SQLite is in the public domain: https://sqlite.org/copyright.html"

    case "$target" in
        *-musl)
            musl=${MUSL_COPYRIGHT:-/usr/share/doc/musl/copyright}
            [ -f "$musl" ] || fail "no musl copyright file at $musl."
            section "musl, the C library"
            cat "$musl"
            ;;
    esac

    # The web pages, built into the binary.
    section "Parts of the Khairan application, copied into the web pages"
    cat web/src/from-app/LICENSE
    (cd web && npm sbom --package-lock-only --sbom-format=cyclonedx) >"$work/web.json"
    jq -r '.components[] | select(any(.properties[]?; .name == "cdx:npm:package:development") | not)
        | (if .group then .group + "/" else "" end) + .name + " " + .version' "$work/web.json" | LC_ALL=C sort -u >"$work/packages"
    [ -s "$work/packages" ] || fail "npm sbom names no package of the web pages."
    while read -r name version; do
        [ -d "web/node_modules/$name" ] || fail "web/node_modules/$name is missing: run npm ci in web/."
        section "$name $version (web pages)"
        texts "web/node_modules/$name" || jq -r '"(No licence file: \(.license // "unknown") applies.)"' "web/node_modules/$name/package.json"
    done <"$work/packages"
} >"$work/notices"
cp "$work/notices" "$out"
