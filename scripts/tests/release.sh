#!/bin/sh
# scripts/sign-release.sh, end to end, in a made-up repository with throwaway keys, a made-up
# GitHub (`gh`) and a made-up registry (`skopeo`). Nothing leaves this computer, and the release
# key is nowhere in it.
#
# With KHAIRAN_TEST_REGISTRY=localhost:5000 (CI, a registry that lives for the job), the made-up
# `skopeo` hands the copies to the real one, pointed at that registry: the push by digest and the
# tag are then tried for real.
set -eu

root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'chmod -R u+w "$work" 2>/dev/null; rm -rf "$work"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 HOME="$work" SOURCE_DATE_EPOCH=1700000000
export GIT_AUTHOR_NAME=Orbis GIT_AUTHOR_EMAIL=releases@orbis.example
export GIT_COMMITTER_NAME=Orbis GIT_COMMITTER_EMAIL=releases@orbis.example
unset KHAIRAN_RELEASE_KEY SSH_AUTH_SOCK
V=1.2.3
name=$V

die() { printf 'FAIL: %s\n' "$*" >&2; [ ! -f "$work/out" ] || sed 's/^/  | /' "$work/out" >&2; exit 1; }
if command -v sha256sum >/dev/null; then
    sha256() { sha256sum <"$1" | awk '{print $1}'; }
else
    sha256() { shasum -a 256 <"$1" | awk '{print $1}'; }
fi
real_skopeo=$(command -v skopeo || true)

# --- A made-up repository, with its origin. ---
ssh-keygen -q -t ed25519 -N '' -C release -f "$work/release-key"
ssh-keygen -q -t ed25519 -N '' -C other -f "$work/other-key"
signers() { printf 'releases@orbis.example namespaces="git,khairan-server-release" %s\n' "$(cut -d' ' -f1,2 "$1.pub")"; }
git init -q --bare -b main "$work/origin.git"
git clone -q "$work/origin.git" "$work/repo" 2>/dev/null
repo=$work/repo
mkdir -p "$repo/scripts/release" "$repo/docs" "$repo/deploy"
cp "$root/scripts/sign-release.sh" "$repo/scripts/"
cp "$root/scripts/release/package.sh" "$repo/scripts/release/"
cp "$root/docs/khairan-server.example.toml" "$repo/docs/"
cp "$root/deploy/khairan-server.service" "$repo/deploy/"
signers "$work/release-key" >"$repo/release-signers"
printf 'The licence.\n\nRequired Notice: Copyright 2027 Orbis (https://orbis.example)\n' >"$repo/LICENSE"
printf '# Orbis\n\nRequired Notice: Copyright 2027 Orbis (https://orbis.example)\n' >"$repo/README.md"
git -C "$repo" checkout -q -b main 2>/dev/null || true
git -C "$repo" add -A
git -C "$repo" commit -q -m release
tag() { git -C "$repo" -c gpg.format=ssh -c user.signingkey="$1" tag -f -s "v$V" -m "v$V" >/dev/null; }
tag "$work/release-key"
git -C "$repo" push -q origin main
git -C "$repo" push -q -f origin "v$V"

# --- The files of a draft. ---
build=$work/build
mkdir -p "$build"
# A file that looks like a Linux program for one machine and holds a page.
program() { # MACHINE-BYTES OUTFILE
    { printf '\177ELF\002\001\001\000\000\000\000\000\000\000\000\000\002\000'; printf '%b' "$1"; printf 'made up <div id="app"></div>\n'; } >"$2"
}
program '\076\000' "$build/amd64"
program '\267\000' "$build/arm64"
echo "made-up notices" >"$build/notices"

# layer DIR OUT: DIR as a gzipped layer.
blob_in() { # LAYOUT FILE -> digest
    d=$(sha256 "$2")
    cp "$2" "$1/blobs/sha256/$d"
    printf 'sha256:%s' "$d"
}
# image OUT AMD64-BINARY ARM64-BINARY [EXTRA-FILE]: an OCI archive like BuildKit's.
image() {
    layout=$work/layout
    rm -rf "$layout"
    mkdir -p "$layout/blobs/sha256"
    printf '{"imageLayoutVersion":"1.0.0"}' >"$layout/oci-layout"
    entries=""
    for arch in amd64 arm64; do
        if [ "$arch" = amd64 ]; then binary=$2; else binary=$3; fi
        rm -rf "$work/layer"
        mkdir "$work/layer"
        cp "$repo/LICENSE" "$work/layer/LICENSE"
        cp "$build/notices" "$work/layer/THIRD-PARTY-NOTICES.txt"
        cp "$binary" "$work/layer/khairan-server"
        set_of="LICENSE THIRD-PARTY-NOTICES.txt khairan-server"
        if [ -n "${4:-}" ]; then echo extra >"$work/layer/$4"; set_of="$set_of $4"; fi
        # shellcheck disable=SC2086 # names without spaces
        (cd "$work/layer" && COPYFILE_DISABLE=1 tar -cf - $set_of) | gzip -n >"$work/layer.tar.gz"
        layer=$(blob_in "$layout" "$work/layer.tar.gz")
        printf '{"architecture":"%s","os":"linux","config":{"User":"65532:65532","Entrypoint":["/khairan-server"]}}' "$arch" >"$work/config.json"
        config=$(blob_in "$layout" "$work/config.json")
        printf '{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","config":{"mediaType":"application/vnd.oci.image.config.v1+json","digest":"%s","size":%s},"layers":[{"mediaType":"application/vnd.oci.image.layer.v1.tar+gzip","digest":"%s","size":%s}]}' \
            "$config" "$(wc -c <"$work/config.json" | tr -d ' ')" "$layer" "$(wc -c <"$work/layer.tar.gz" | tr -d ' ')" >"$work/manifest.json"
        manifest=$(blob_in "$layout" "$work/manifest.json")
        entries="$entries${entries:+,}{\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\"digest\":\"$manifest\",\"size\":$(wc -c <"$work/manifest.json" | tr -d ' '),\"platform\":{\"architecture\":\"$arch\",\"os\":\"linux\"}}"
    done
    printf '{"schemaVersion":2,"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[%s]}' "$entries" >"$work/index.json"
    digest=$(blob_in "$layout" "$work/index.json")
    printf '{"schemaVersion":2,"manifests":[{"mediaType":"application/vnd.oci.image.index.v1+json","digest":"%s","size":%s}]}' \
        "$digest" "$(wc -c <"$work/index.json" | tr -d ' ')" >"$layout/index.json"
    (cd "$layout" && COPYFILE_DISABLE=1 tar -cf "$1" blobs index.json oci-layout)
    echo "$digest" >"$work/digest"
}

draft=$work/draft
mkdir "$draft"
for arch in amd64 arm64; do
    sh "$repo/scripts/release/package.sh" "$V" "$arch" "$build/$arch" "$build/notices" "$draft"
done
image "$draft/khairan-server-$name-image.tar" "$build/amd64" "$build/arm64"
DIGEST=$(cat "$work/digest")
for sbom in linux-amd64 linux-arm64 web; do
    printf '{"bomFormat":"CycloneDX","metadata":{"component":{"version":"%s"}},"components":[{"name":"made-up"}]}\n' "$V" >"$draft/khairan-server-$V-$sbom.cdx.json"
done
echo '{"made":"up"}' >"$draft/khairan-server-$V.sigstore.json"

# The packaging is the same file when run again.
sh "$repo/scripts/release/package.sh" "$V" amd64 "$build/amd64" "$build/notices" "$work/again"
cmp "$draft/khairan-server-$V-linux-amd64.tar.gz" "$work/again/khairan-server-$V-linux-amd64.tar.gz" || die "package.sh is not reproducible"

# --- The made-up gh and skopeo. ---
state=$work/state
mkdir -p "$work/bin"
cat >"$work/bin/gh" <<'GH'
#!/bin/sh
# The GitHub of the test: one release, in $STATE/assets.
echo "gh $*" >>"$STATE/log"
case "$1 $2" in
    "auth status") exit 0 ;;
    "release view")
        printf '{"isDraft":%s,"assets":[' "$(cat "$STATE/draft")"
        sep=""
        for f in "$STATE"/assets/*; do printf '%s{"name":"%s"}' "$sep" "$(basename "$f")"; sep=,; done
        echo ']}' ;;
    "release download")
        while [ "$1" != -D ]; do shift; done
        cp "$STATE"/assets/* "$2/" ;;
    "release upload")
        [ "$(cat "$STATE/draft")" = true ] || { echo "immutable" >&2; exit 1; }
        for f in "$@"; do case "$f" in /*) cp "$f" "$STATE/assets/" ;; esac; done ;;
    "release edit")
        [ ! -f "$STATE/fail-publish" ] || { rm "$STATE/fail-publish"; exit 1; }
        echo false >"$STATE/draft" ;;
    "attestation verify")
        if [ -f "$STATE/bad-attestation" ]; then
            case "$3" in *"$(cat "$STATE/bad-attestation")") echo "no matching attestation" >&2; exit 1 ;; esac
        fi ;;
    api\ repos/khairan-app/khairan/contents/*) cat "$STATE/app-signers" ;;
    api\ repos/*) echo true ;;
    *) echo "unexpected: gh $*" >&2; exit 1 ;;
esac
GH
cat >"$work/bin/skopeo" <<'SKOPEO'
#!/bin/sh
# The registry of the test: $STATE/registry holds one file per reference, the manifest it names.
echo "skopeo $*" >>"$STATE/log"
command=$1
shift
if [ -f "$STATE/fail-$command" ]; then
    # Fail the copy whose target holds the word in the file.
    for last in "$@"; do :; done
    case "$last" in *"$(cat "$STATE/fail-$command")"*) rm "$STATE/fail-$command"; exit 1 ;; esac
fi
if [ -n "${KHAIRAN_TEST_REGISTRY:-}" ]; then
    # The real skopeo, on the registry of the job, plain HTTP, in a repository of this test.
    n=$#
    while [ "$n" -gt 0 ]; do
        a=$1
        shift
        case "$a" in docker://ghcr.io/*) a="docker://$KHAIRAN_TEST_REGISTRY/$KHAIRAN_TEST_NAMESPACE/${a#docker://ghcr.io/}" ;; esac
        set -- "$@" "$a"
        n=$((n - 1))
    done
    case "$command" in
        inspect) exec "$REAL_SKOPEO" inspect --tls-verify=false "$@" ;;
        copy) exec "$REAL_SKOPEO" copy --src-tls-verify=false --dest-tls-verify=false "$@" ;;
    esac
fi
key() { printf '%s' "$1" | sed 's|^docker://||; s|[/@:]|_|g'; }
case "$command" in
    inspect)
        for last in "$@"; do :; done
        cat "$STATE/registry/$(key "$last")" 2>/dev/null || exit 1 ;;
    copy)
        from="" to=""
        for a in "$@"; do case "$a" in -*) ;; *) from=$to; to=$a ;; esac; done
        case "$from" in
            oci-archive:*)
                digest=$(tar -xOf "${from#oci-archive:}" index.json | jq -r '.manifests[0].digest')
                tar -xOf "${from#oci-archive:}" "blobs/sha256/${digest#sha256:}" >"$STATE/registry/$(key "$to")" ;;
            *) cp "$STATE/registry/$(key "$from")" "$STATE/registry/$(key "$to")" ;;
        esac ;;
esac
SKOPEO
chmod +x "$work/bin/gh" "$work/bin/skopeo"
export STATE="$state" REAL_SKOPEO="$real_skopeo"
export PATH="$work/bin:$PATH"

count=0
# A fresh draft and an empty registry.
reset() {
    rm -rf "$state"
    mkdir -p "$state/assets" "$state/registry"
    cp "$draft"/* "$state/assets/"
    echo true >"$state/draft"
    : >"$state/log"
    signers "$work/release-key" >"$state/app-signers"
    count=$((count + 1))
    export KHAIRAN_TEST_NAMESPACE="t$$-$count"
}
# sign ANSWER [ARGS]: the script, in the made-up repository.
sign() {
    answer=$1
    shift
    printf '%s\n' "$answer" | sh "$repo/scripts/sign-release.sh" "$V" --key "$work/release-key" "$@" >"$work/out" 2>&1
}
said() { grep -qF "$1" "$work/out" || die "expected: $1"; }
# refused TEXT: the script stops, saying TEXT, and nothing was uploaded, pushed or published.
refused() {
    if sign y; then die "not refused: $1"; fi
    said "$1"
    if grep -Eq '^(gh release (upload|edit)|skopeo copy)' "$state/log"; then die "something was sent: $1"; fi
}
line_of() { grep -n "$1" "$state/log" | head -1 | cut -d: -f1; }
tagged() { "$work/bin/skopeo" inspect --raw "docker://ghcr.io/khairan-app/khairan-server:$V" 2>/dev/null >"$work/manifest" && [ "sha256:$(sha256 "$work/manifest")" = "$DIGEST" ]; }

# --- A release, from the draft to the tag of the image. ---
reset
sign y || die "a good draft was refused"
said "khairan-server $V is out."
[ "$(cat "$state/draft")" = false ] || die "not published"
tagged || die "the image is not tagged with its digest"
ssh-keygen -Y verify -f "$repo/release-signers" -I releases@orbis.example -n khairan-server-release \
    -s "$state/assets/SHA256SUMS.sig" <"$state/assets/SHA256SUMS" >/dev/null || die "the signature does not verify"
if ssh-keygen -Y verify -f "$repo/release-signers" -I releases@orbis.example -n steno-release \
    -s "$state/assets/SHA256SUMS.sig" <"$state/assets/SHA256SUMS" >/dev/null 2>&1; then die "it passes as the application's"; fi
grep -qx "${DIGEST#sha256:}  ghcr.io/khairan-app/khairan-server:$V" "$state/assets/SHA256SUMS" || die "no image digest in SHA256SUMS"
# What an operator runs: the image's line is passed over.
if command -v sha256sum >/dev/null; then check="sha256sum -c"; else check="shasum -a 256 -c"; fi
(cd "$state/assets" && $check --ignore-missing SHA256SUMS >/dev/null) || die "the operator's check fails"
[ "$(line_of 'release upload')" -lt "$(line_of 'skopeo copy')" ] || die "pushed before SHA256SUMS was on the draft"
[ "$(line_of 'skopeo copy')" -lt "$(line_of 'release edit')" ] || die "published before the image was pushed"
grep -q -- "skopeo copy .*oci-archive:.* docker://.*@$DIGEST" "$state/log" || die "not pushed by its digest"
grep -q -- "--source-ref refs/tags/v$V --source-digest $(git -C "$repo" rev-parse HEAD)" "$state/log" || die "attestation not tied to the tag's commit"

# Run again on the published release: nothing is changed.
: >"$state/log"
sign y || die "a second run failed"
said "nothing left to do"
if grep -Eq '^(gh release (upload|edit)|skopeo copy)' "$state/log"; then die "the second run changed something"; fi

# --- Answering no, then yes: the signature is kept. ---
reset
sign n || die "answering no is not a failure"
said "Nothing pushed or published."
[ "$(cat "$state/draft")" = true ] || die "published after no"
if grep -q '^skopeo copy' "$state/log"; then die "pushed after no"; fi
cp "$state/assets/SHA256SUMS.sig" "$work/first.sig"
sign y || die "the run after a no failed"
said "already holds these sums"
cmp -s "$work/first.sig" "$state/assets/SHA256SUMS.sig" || die "signed again"

# --- Each step can be run again after it failed. ---
reset
echo "@sha256" >"$state/fail-copy"
if sign y; then die "a failed push went unseen"; fi
[ "$(cat "$state/draft")" = true ] || die "published although the push failed"
sign y || die "the run after a failed push failed"
tagged || die "no tag after the retry"
reset
: >"$state/fail-publish"
if sign y; then die "a failed publication went unseen"; fi
if tagged; then die "tagged although not published"; fi
sign y || die "the run after a failed publication failed"
tagged || die "no tag after the retry"
reset
echo ":$V" >"$state/fail-copy"
if sign y; then die "a failed tag went unseen"; fi
[ "$(cat "$state/draft")" = false ] || die "not published before the tag"
sign y || die "the image of a published release could not be tagged"
tagged || die "no tag after the retry"

# --- What is refused. ---
reset
echo "linux-arm64.tar.gz" >"$state/bad-attestation"
refused "was not built by the Release workflow"
reset
rm "$state/assets/khairan-server-$V-web.cdx.json"
refused "is missing from the release"
reset
echo x >"$state/assets/extra.bin"
refused "which nothing would sign"
reset
printf '%s\n' "releases@orbis.example namespaces=\"git\" $(cut -d' ' -f1,2 "$work/other-key.pub")" >"$state/app-signers"
refused "that the application's file does not"
reset
if printf 'y\n' | sh "$repo/scripts/sign-release.sh" "$V" --key "$work/other-key" >"$work/out" 2>&1; then die "signed with another key"; fi
said "matches no key of release-signers"
[ ! -f "$state/assets/SHA256SUMS.sig" ] || die "uploaded a signature by another key"

reset
program '\076\000' "$build/altered" && echo altered >>"$build/altered"
image "$state/assets/khairan-server-$V-image.tar" "$build/altered" "$build/arm64"
refused "is not the archive's"
reset
image "$state/assets/khairan-server-$V-image.tar" "$build/amd64" "$build/arm64" surprise
refused "holds:"
reset
sh "$repo/scripts/release/package.sh" "$V" amd64 "$build/arm64" "$build/notices" "$state/assets"
refused "is not for amd64"
reset
echo "# changed" >>"$repo/deploy/khairan-server.service"
sh "$repo/scripts/release/package.sh" "$V" amd64 "$build/amd64" "$build/notices" "$state/assets"
git -C "$repo" checkout -q deploy/khairan-server.service
refused "is not the one of v$V"
reset
echo "another image" >"$state/registry/ghcr.io_khairan-app_khairan-server_$V"
[ -n "${KHAIRAN_TEST_REGISTRY:-}" ] || refused "is already another image"

reset
tag "$work/other-key"
git -C "$repo" push -q -f origin "v$V"
refused "is not signed by a release key"
git -C "$repo" tag -f "v$V" >/dev/null
git -C "$repo" push -q -f origin "v$V"
reset
refused "is not an annotated tag"

# Without the notice in the tag's README.
printf '# Orbis\n' >"$repo/README.md"
git -C "$repo" commit -q -am "no notice"
tag "$work/release-key"
git -C "$repo" push -q origin main
git -C "$repo" push -q -f origin "v$V"
reset
refused "issue #15"

# --- A trial: a local folder, no GitHub, no registry, a key made for it. ---
reset
rm -rf "$work/trial"
cp -R "$draft" "$work/trial"
sh "$repo/scripts/sign-release.sh" "$V" --trial "$work/trial" >"$work/out" 2>&1 || die "the trial failed"
said "Trial done"
said "a release would stop here"
[ ! -s "$state/log" ] || die "the trial called gh or skopeo"
ssh-keygen -Y verify -f "$work/trial/trial-signers" -I trial@localhost -n khairan-server-release \
    -s "$work/trial/SHA256SUMS.sig" <"$work/trial/SHA256SUMS" >/dev/null || die "the trial's signature does not verify"
[ -z "$(find "$work/trial" -name '.work.*')" ] || die "the trial left its work folder"
[ -z "$(git -C "$repo" status --porcelain)" ] || die "the trial changed the clone"

echo "release: ok"
