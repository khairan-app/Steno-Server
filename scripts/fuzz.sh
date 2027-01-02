#!/bin/sh
# Runs the fuzz targets of what the server reads of an upload (fuzz/, docs/design.md, section 7), side by side.
#
#   sh scripts/fuzz.sh [--quiet] [seconds] [target...]    a minute and every target when nothing is said
#   sh scripts/fuzz.sh replay <target> <file>             one file that was found
#
# It needs rustup, which gets the compiler of fuzz/rust-toolchain.toml, and the cargo-fuzz below. A file that is found
# stays in fuzz/artifacts/<target>/. It may show a flaw of servers in service: SECURITY.md says where to report it, and
# --quiet, for the public log of the CI, says that there is one and nothing of it.
set -eu

cargo_fuzz=0.13.2
all='file archive text content'

from=$PWD
root=$(cd "$(dirname "$0")/.." && pwd)
fail() { printf '%s\n' "$*" >&2; exit 1; }
# The file there chooses the compiler: for these commands only.
cd "$root/fuzz"

command -v cargo > /dev/null || fail 'cargo is needed, from rustup: https://rustup.rs'
# The first command gets the compiler, where it is not there yet.
version=$(cargo --version) || fail 'the compiler of fuzz/rust-toolchain.toml is needed, and could not be had: see above'
case $version in
    *-nightly*) ;;
    *) fail "the compiler of fuzz/rust-toolchain.toml is needed, which rustup gets: this one is $version" ;;
esac
[ "$(cargo fuzz --version 2>/dev/null)" = "cargo-fuzz $cargo_fuzz" ] \
    || fail "cargo-fuzz $cargo_fuzz is needed: (cd fuzz && cargo install --locked cargo-fuzz --version $cargo_fuzz)"

# The targets read files with the versions the server is built with: its Cargo.lock, and the crates that they alone need.
# A crate of this repository has no source, and is not listed.
packages() {
    awk '/^name = / { name = $3 } /^version = "/ { version = $3 } /^source = / { print name, version, $3 }' "$@" | LC_ALL=C sort -u
}
mkdir -p target/logs
cat ../Cargo.lock added.lock > Cargo.lock
cargo metadata --format-version 1 > /dev/null
packages ../Cargo.lock added.lock > target/expected
chosen=$(packages Cargo.lock | LC_ALL=C comm -13 target/expected -)
for name in $(printf '%s\n' "$chosen" | cut -d '"' -f 2); do
    if grep -q "^$name = " Cargo.toml && grep -qx "name = \"$name\"" ../Cargo.lock; then
        fail "fuzz/Cargo.toml asks for another $name than the server: write there what the server's Cargo.toml says"
    fi
done
[ -z "$chosen" ] || fail "cargo chose versions that neither Cargo.lock nor fuzz/added.lock holds: write them in fuzz/added.lock
$chosen"

# Without cfg(fuzzing), which changes what some crates do. A release build of the server asks for its web pages.
build='--dev --no-cfg-fuzzing'
# More than 20 s for one file, 300 MB asked for at once or 2 GB in all stop a target as a panic does, in a search as when a
# file is played again. What is decompressed of a file, 128 MB at most, asks for 256 MB at once as it grows; the entry made
# to go past it holds 300 MB.
limits='-timeout=20 -malloc_limit_mb=300 -rss_limit_mb=2048'

if [ "${1:-}" = replay ]; then
    [ $# = 3 ] || fail 'replay <target> <file>'
    case $3 in /*) file=$3 ;; *) file=$from/$3 ;; esac
    # shellcheck disable=SC2086
    exec cargo fuzz run $build "$2" "$file" -- $limits
fi

quiet=
if [ "${1:-}" = --quiet ]; then quiet=1; shift; fi
seconds=60
case ${1:-} in '' | *[!0-9]*) ;; *) seconds=$1; shift ;; esac
targets=${*:-$all}
for target in $targets; do
    case " $all " in *" $target "*) ;; *) fail "no target is called $target: $all" ;; esac
done

hidden() { printf '%s: STOPPED. What it found is not shown, since this log is public: docs/design.md, section 7, says what to do.\n' "$1"; }

# The files to start from, and each target on them. What does not build is no finding, and is always said.
export KHAIRAN_SEEDS="$PWD/corpus"
if [ -z "$quiet" ]; then
    cargo test --locked --quiet
else
    cargo test --locked --quiet --no-run
    if ! cargo test --locked > target/logs/seeds 2>&1; then
        stopped=$(sed -n 's/^test seeds_of_\([a-z]*\) .*FAILED$/\1/p' target/logs/seeds)
        for target in ${stopped:-fuzz/tests}; do hidden "$target"; done
        exit 1
    fi
fi
# shellcheck disable=SC2086
cargo fuzz build $build

pids=
for target in $targets; do
    # shellcheck disable=SC2086
    cargo fuzz run $build "$target" -- $limits -max_total_time="$seconds" \
        -max_len=16384 -len_control=0 -dict="$PWD/dictionary" -print_final_stats=1 > "target/logs/$target" 2>&1 &
    pids="$pids $target:$!"
done

status=0
for pid in $pids; do
    target=${pid%:*}
    if wait "${pid#*:}"; then
        printf '%s: nothing found. %s\n' "$target" "$(grep 'DONE ' "target/logs/$target" | tr '\t' ' ')"
        continue
    fi
    status=1
    if [ -n "$quiet" ]; then
        hidden "$target"
    else
        printf '%s: STOPPED. All it said is in fuzz/target/logs/%s, and the file it found in fuzz/artifacts/%s/:\n' "$target" "$target" "$target"
        grep -A 2 -E 'panicked at|ERROR: |SUMMARY: |Test unit written' "target/logs/$target" || tail -n 20 "target/logs/$target"
    fi
done
exit $status
