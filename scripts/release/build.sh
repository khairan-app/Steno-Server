#!/bin/sh
# Builds the static binary of TARGET so that the same commit gives the same file on another
# machine, in another folder (.github/workflows/release.yml builds each target twice and compares).
# The web pages go into the binary: build them first (`npm ci && npm run build` in web/).
#
#   scripts/release/build.sh x86_64-unknown-linux-musl
#
# The result: ${CARGO_TARGET_DIR:-target}/TARGET/release/khairan-server
set -eu

target=${1:?usage: scripts/release/build.sh TARGET}
cd "$(dirname "$0")/../.."
root=$(pwd)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
target_dir=${CARGO_TARGET_DIR:-$root/target}

# What would otherwise differ: the folders written into the binary (panic messages of the crates,
# __FILE__ in SQLite's and AWS-LC's C code) and the dates the C code may embed (__DATE__).
# The target folder is named last: the last rule that fits a path wins.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
export CARGO_INCREMENTAL=0
export RUSTFLAGS="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$root=/source --remap-path-prefix=$target_dir=/target"
export CFLAGS="-ffile-prefix-map=$cargo_home=/cargo -ffile-prefix-map=$root=/source -ffile-prefix-map=$target_dir=/target"

cargo build --locked --release --target "$target" --package khairan-server
