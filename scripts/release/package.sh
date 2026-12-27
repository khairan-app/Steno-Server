#!/bin/sh
# The archive of one architecture: the binary, the example configuration, the systemd unit, the
# licence and the notices. Owners, modes, dates and order are fixed: the same content gives the
# same file.
#
#   scripts/release/package.sh VERSION amd64|arm64 BINARY NOTICES OUTDIR
#
# The other files come from this clone; their date is SOURCE_DATE_EPOCH, else the last commit's.
set -eu

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }
[ $# = 5 ] || fail "usage: scripts/release/package.sh VERSION ARCH BINARY NOTICES OUTDIR"
version=$1 arch=$2
absolute() { case "$1" in /*) printf '%s\n' "$1" ;; *) printf '%s\n' "$(pwd)/$1" ;; esac; }
binary=$(absolute "$3") notices=$(absolute "$4") out=$(absolute "$5")
case "$arch" in amd64 | arm64) ;; *) fail "unknown architecture: $arch" ;; esac
cd "$(dirname "$0")/../.."
epoch=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
name="khairan-server-$version-linux-$arch"
mkdir "$work/$name"
cp "$binary" "$work/$name/khairan-server"
cp docs/khairan-server.example.toml "$work/$name/config.example.toml"
cp deploy/khairan-server.service "$work/$name/khairan-server.service"
cp LICENSE "$work/$name/LICENSE"
cp "$notices" "$work/$name/THIRD-PARTY-NOTICES.txt"
chmod 755 "$work/$name" "$work/$name/khairan-server"
chmod 644 "$work/$name/config.example.toml" "$work/$name/khairan-server.service" "$work/$name/LICENSE" "$work/$name/THIRD-PARTY-NOTICES.txt"
# `date -d` is GNU's, `date -r` BSD's.
stamp=$(TZ=UTC date -d "@$epoch" +%Y%m%d%H%M.%S 2>/dev/null || TZ=UTC date -r "$epoch" +%Y%m%d%H%M.%S)
TZ=UTC touch -t "$stamp" "$work/$name"/* "$work/$name"

if tar --version 2>/dev/null | grep -q GNU; then
    set -- --owner=0 --group=0 --numeric-owner
else
    set -- --uid 0 --gid 0 --uname '' --gname ''
fi
mkdir -p "$out"
# COPYFILE_DISABLE: macOS's tar would add files of its own for extended attributes.
(cd "$work" && COPYFILE_DISABLE=1 tar "$@" --format ustar --no-recursion -cf - \
    "$name" "$name/LICENSE" "$name/THIRD-PARTY-NOTICES.txt" "$name/config.example.toml" \
    "$name/khairan-server" "$name/khairan-server.service") | gzip -n -9 >"$out/$name.tar.gz"
