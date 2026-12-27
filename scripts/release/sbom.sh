#!/bin/sh
# The list of components (CycloneDX 1.5, JSON) of the binary of a target, or of the web
# application. No date and no random number: the same commit gives the same file.
#
#   scripts/release/sbom.sh binary TARGET OUTFILE
#   scripts/release/sbom.sh web OUTFILE
#
# Made with cargo, npm and jq, so that no other tool has to be fetched into the release.
set -eu

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }
usage="usage: scripts/release/sbom.sh binary TARGET OUTFILE | web OUTFILE"

case "${1:-}" in
    binary) [ $# = 3 ] || fail "$usage"; target=$2; out=$3 ;;
    web) [ $# = 2 ] || fail "$usage"; out=$2 ;;
    *) fail "$usage" ;;
esac
case "$out" in /*) ;; *) out="$(pwd)/$out" ;; esac
kind=$1
cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
version=$(awk '/^\[/ { s = ($0 == "[workspace.package]") } s && /^version = "/ { split($0, q, "\""); print q[2]; exit }' Cargo.toml)

if [ "$kind" = web ]; then
    (cd web && npm sbom --package-lock-only --sbom-format=cyclonedx) >"$work/npm.json"
    # Development tools are not in the pages; the date and the serial number change at each run.
    jq --arg v "$version" '
        [.components[] | select(any(.properties[]?; .name == "cdx:npm:package:development") | not)] as $kept
        | {bomFormat, specVersion, version: 1,
           metadata: {component: {type: "application", name: "khairan-server-web", version: $v, "bom-ref": .metadata.component["bom-ref"]}},
           components: ($kept | sort_by(."bom-ref"))}' "$work/npm.json" >"$out"
    exit 0
fi

cargo metadata --locked --format-version 1 --filter-platform "$target" >"$work/metadata.json"
cargo tree --locked --package khairan-server --target "$target" --edges normal --prefix none --format '{p}' \
    | awk '{ sub(/^v/, "", $2); print $1 " " $2 }' | LC_ALL=C sort -u >"$work/linked"
# The versions of the C libraries compiled into two of the crates.
folder_of() { jq -r --arg n "$1" '.packages[] | select(.name == $n) | .manifest_path' "$work/metadata.json" | head -1 | sed 's|/Cargo.toml$||'; }
sqlite=$(sed -n 's/^#define SQLITE_VERSION  *"\(.*\)"$/\1/p' "$(folder_of libsqlite3-sys)/sqlite3/sqlite3.h")
awslc=$(grep -rh '^#define AWSLC_VERSION_NUMBER_STRING "[0-9]' "$(folder_of aws-lc-sys)/aws-lc/include" | sed 's/.*"\(.*\)".*/\1/' | head -1)
[ -n "$sqlite" ] && [ -n "$awslc" ] || fail "the version of SQLite or of AWS-LC is not where it was."
sed -n '/^\[\[package\]\]/,$p' Cargo.lock | awk '
    /^name = / { split($0, q, "\""); name = q[2] }
    /^version = / { split($0, q, "\""); version = q[2] }
    /^checksum = / { split($0, q, "\""); print name " " version " " q[2] }' >"$work/checksums"

jq -n --arg v "$version" --arg target "$target" --arg sqlite "$sqlite" --arg awslc "$awslc" \
    --rawfile linked "$work/linked" --rawfile checksums "$work/checksums" --slurpfile meta "$work/metadata.json" '
    def lines: split("\n") | map(select(length > 0) | split(" "));
    ($checksums | lines | map({key: (.[0] + " " + .[1]), value: .[2]}) | from_entries) as $sums
    | ($meta[0].packages | map({key: (.name + " " + .version), value: .license}) | from_entries) as $licenses
    | {bomFormat: "CycloneDX", specVersion: "1.5", version: 1,
       metadata: {component: {type: "application", name: "khairan-server", version: $v, properties: [{name: "rust:target", value: $target}]}},
       components: (
         ($linked | lines | map(select(.[0] != "khairan-server") | (.[0] + " " + .[1]) as $id
            | {type: "library", name: .[0], version: .[1], purl: "pkg:cargo/\(.[0])@\(.[1])"}
              + (if $licenses[$id] then {licenses: [{expression: ($licenses[$id] | gsub("/"; " OR "))}]} else {} end)
              + (if $sums[$id] then {hashes: [{alg: "SHA-256", content: $sums[$id]}]} else {} end)))
         + [{type: "library", name: "SQLite", version: $sqlite, description: "C, compiled in by libsqlite3-sys"},
            {type: "library", name: "AWS-LC", version: $awslc, description: "C, compiled in by aws-lc-sys"}])}' >"$out"
