#!/bin/sh
# Signs a khairan-server release drafted by the Release workflow, pushes its image and publishes
# it. Run it on the maintainer's computer, from a clone of the repository: the release key never
# goes to GitHub. RELEASING.md has the checklist.
#
#   scripts/sign-release.sh 1.0.0                        # key: git config user.signingkey
#   scripts/sign-release.sh 1.0.0 --key ~/.ssh/release.pub
#   scripts/sign-release.sh 1.0.0 --trial <folder>       # rehearsal on the draft's files
#
# Nothing leaves this computer until every check passes and you answer the question:
#   1. the tag vX.Y.Z is annotated, on main, and signed by a key of release-signers (read from
#      main), which names no key that the Khairan application's file does not;
#   2. LICENSE and README.md of the tag carry the licence's "Required Notice:" line;
#   3. the release holds exactly the expected files, each built by .github/workflows/release.yml
#      from this tag (attestation);
#   4. the archives hold what they should, and the image holds the archives' binaries;
#   5. SHA256SUMS lists the files and the image's digest, is signed (namespace
#      "khairan-server-release") and the signature checked; both go on the draft;
#   6. asked, it pushes the image by its digest, publishes the release, then tags the image.
# Every step can be run again after a failure: what is already done is checked and kept. A
# published release is never changed; only its image can still be pushed and tagged.
#
# The image is not in any registry before step 6: an image can be pulled as soon as it is pushed,
# so it waits as a file of the draft until its digest is in a signed SHA256SUMS.
#
# --trial reads the files from a folder (the artifacts of a dry run of the workflow, or a
# download of a draft), runs the checks of steps 2 and 4 and signs with a key made for the
# occasion and thrown away. It calls neither GitHub nor a registry, and writes in that folder
# only. No attestation is checked, and a missing notice is only reported.
#
# Needs git, ssh-keygen, jq, tar, sha256sum or shasum; and for a release, gh (signed in) and
# skopeo, logged in to ghcr.io with a token that may write packages.
set -eu

REPO=khairan-app/khairan-server
APP_REPO=khairan-app/khairan
APP_SIGNERS=crates/khairan-core/release-signers
IMAGE=ghcr.io/khairan-app/khairan-server
NAMESPACE=khairan-server-release

say() { printf '%s\n' "$*"; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }
usage="usage: scripts/sign-release.sh X.Y.Z [--key path] | X.Y.Z --trial <folder>"

VERSION="" KEY=${KHAIRAN_RELEASE_KEY:-} TRIAL=""
while [ $# -gt 0 ]; do
    case "$1" in
        --key) [ $# -ge 2 ] || fail "--key needs a path"; KEY=$2; shift 2 ;;
        --trial) [ $# -ge 2 ] || fail "--trial needs a folder"; TRIAL=$2; shift 2 ;;
        -h | --help) awk 'NR > 1 && !/^#/ { exit } NR > 1 { sub(/^# ?/, ""); print }' "$0"; exit 0 ;;
        -*) fail "unknown option: $1" ;;
        *) [ -z "$VERSION" ] || fail "one version only"; VERSION=${1#v}; shift ;;
    esac
done
[ -n "$VERSION" ] || fail "$usage"
printf '%s\n' "$VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail "invalid version: $VERSION (expected X.Y.Z)"
TAG="v$VERSION"

for tool in git ssh-keygen jq tar awk od; do
    command -v "$tool" >/dev/null || fail "$tool is missing."
done
if command -v sha256sum >/dev/null; then
    sha256() { sha256sum <"$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null; then
    sha256() { shasum -a 256 <"$1" | awk '{print $1}'; }
else
    fail "sha256sum or shasum is missing."
fi
if [ -z "$TRIAL" ]; then
    for tool in gh skopeo; do
        command -v "$tool" >/dev/null || fail "$tool is missing."
    done
    gh auth status >/dev/null 2>&1 || fail "gh is not signed in: run gh auth login."
else
    [ -d "$TRIAL" ] || fail "no folder $TRIAL."
    TRIAL=$(cd "$TRIAL" && pwd)
fi

ROOT=$(git -C "$(dirname "$0")" rev-parse --show-toplevel) || fail "run this script from a clone of $REPO."
cd "$ROOT"
if [ -z "$TRIAL" ]; then
    TMP=$(mktemp -d)
else
    TMP=$(mktemp -d "$TRIAL/.work.XXXXXX")
fi
trap 'rm -rf "$TMP"' EXIT

# The files of a release, besides SHA256SUMS and its signature.
ARCHIVE_AMD64="khairan-server-$VERSION-linux-amd64.tar.gz"
ARCHIVE_ARM64="khairan-server-$VERSION-linux-arm64.tar.gz"
IMAGE_TAR="khairan-server-$VERSION-image.tar"
SBOMS="khairan-server-$VERSION-linux-amd64.cdx.json khairan-server-$VERSION-linux-arm64.cdx.json khairan-server-$VERSION-web.cdx.json"
BUNDLE="khairan-server-$VERSION.sigstore.json"
SIGNED_FILES="$ARCHIVE_AMD64 $ARCHIVE_ARM64 $IMAGE_TAR $SBOMS $BUNDLE"

# signed_by SIGNERS SUMS SIG: the signature matches a key of that file, in this namespace.
signed_by() {
    # shellcheck disable=SC2013 # a principal has no space: one word each
    for principal in $(grep -v '^#' "$1" | awk 'NF { print $1 }' | sort -u); do
        if ssh-keygen -Y verify -f "$1" -I "$principal" -n "$NAMESPACE" -s "$3" <"$2" >/dev/null 2>&1; then
            return 0
        fi
    done
    return 1
}

# The type and value of each key of an allowed_signers file.
keys_of() {
    grep -v '^#' "$1" | awk '{ for (i = 2; i < NF; i++) if ($i ~ /^(ssh-|sk-ssh-|ecdsa-|sk-ecdsa-)/) { print $i " " $(i + 1); break } }'
}

# --- 1. The tag, and the keys. ---
if [ -z "$TRIAL" ]; then
    say "Fetching main and $TAG..."
    git fetch --quiet --force origin "+refs/heads/main:refs/remotes/origin/main" "refs/tags/$TAG:refs/tags/$TAG" \
        || fail "could not fetch main and $TAG from origin."
    # Keys from main, never from the tagged commit or the working tree: a side commit could add its own.
    git show origin/main:release-signers >"$TMP/release-signers" || fail "no release-signers on main."
    grep -v '^#' "$TMP/release-signers" | grep "namespaces=" | grep -q "$NAMESPACE" \
        || fail "release-signers on main does not allow the \"$NAMESPACE\" namespace."
    gh api "repos/$APP_REPO/contents/$APP_SIGNERS" -H 'Accept: application/vnd.github.raw+json' >"$TMP/app-signers" \
        || fail "could not read the application's release keys ($APP_REPO, $APP_SIGNERS)."
    keys_of "$TMP/release-signers" >"$TMP/keys"
    keys_of "$TMP/app-signers" >"$TMP/app-keys"
    [ -s "$TMP/keys" ] || fail "release-signers on main names no key."
    while read -r key; do
        grep -qxF "$key" "$TMP/app-keys" || fail "release-signers names a key that the application's file does not: not signing."
    done <"$TMP/keys"
    [ "$(git cat-file -t "refs/tags/$TAG")" = tag ] || fail "$TAG is not an annotated tag."
    git cat-file tag "refs/tags/$TAG" | sed '/^$/q' | grep -qxF "tag $TAG" || fail "$TAG carries another name."
    git -c gpg.format=ssh -c gpg.ssh.program=ssh-keygen \
        -c gpg.ssh.allowedSignersFile="$TMP/release-signers" -c gpg.ssh.revocationFile= \
        -c gpg.program=false -c gpg.openpgp.program=false -c gpg.x509.program=false \
        verify-tag "refs/tags/$TAG" >/dev/null 2>&1 || fail "$TAG is not signed by a release key."
    COMMIT=$(git rev-parse "refs/tags/$TAG^{commit}")
    git merge-base --is-ancestor "$COMMIT" origin/main || fail "$TAG is not on main."
    say "Tag $TAG: signed by a release key, on main."
else
    if COMMIT=$(git rev-parse --verify --quiet "refs/tags/$TAG^{commit}"); then
        say "Trial: comparing with the tag $TAG (its signature is not checked)."
    else
        COMMIT=$(git rev-parse HEAD)
        say "Trial: no tag $TAG, comparing with HEAD."
    fi
fi

# --- 2. The licence's notice (#15). ---
has_notice() { git show "$COMMIT:$1" | grep -q '^Required Notice: '; }
if ! { has_notice LICENSE && has_notice README.md; }; then
    notice="LICENSE and README.md need the licence's \"Required Notice:\" line (issue #15) before a release can be signed."
    [ -n "$TRIAL" ] || fail "$notice"
    say "Trial: a release would stop here: $notice"
fi

# --- 3. The files, and where they come from. ---
mkdir "$TMP/files"
if [ -z "$TRIAL" ]; then
    gh release view "$TAG" -R "$REPO" --json isDraft,assets >"$TMP/release.json" 2>/dev/null \
        || fail "no release $TAG on GitHub (has the Release workflow run?)."
    DRAFT=$(jq -r .isDraft "$TMP/release.json")
    jq -r '.assets[].name' "$TMP/release.json" >"$TMP/assets"
    for f in $SIGNED_FILES; do
        grep -qxF "$f" "$TMP/assets" || fail "$f is missing from the release: wait for the workflow, or re-run its failed jobs."
    done
    while read -r f; do
        case " $SIGNED_FILES SHA256SUMS SHA256SUMS.sig " in
            *" $f "*) ;;
            *) fail "the release holds $f, which nothing would sign: remove it." ;;
        esac
    done <"$TMP/assets"
    say "Downloading the files..."
    gh release download "$TAG" -R "$REPO" -D "$TMP/files" || fail "the download failed: run again."
    for f in $SIGNED_FILES; do
        [ "$f" != "$BUNDLE" ] || continue
        gh attestation verify "$TMP/files/$f" --bundle "$TMP/files/$BUNDLE" --repo "$REPO" \
            --signer-workflow "$REPO/.github/workflows/release.yml" --source-ref "refs/tags/$TAG" \
            --source-digest "$COMMIT" --deny-self-hosted-runners >/dev/null 2>"$TMP/attestation.log" \
            || { sed 's/^/  /' "$TMP/attestation.log" >&2; fail "$f was not built by the Release workflow from $TAG: not signing."; }
        say "Attestation OK: $f"
    done
else
    for f in $SIGNED_FILES; do
        if [ "$f" = "$BUNDLE" ] && [ ! -f "$TRIAL/$f" ]; then
            SIGNED_FILES="$ARCHIVE_AMD64 $ARCHIVE_ARM64 $IMAGE_TAR $SBOMS"
            continue
        fi
        [ -f "$TRIAL/$f" ] || fail "$f is missing from $TRIAL."
        cp "$TRIAL/$f" "$TMP/files/$f"
    done
fi

# --- 4. What the files hold. ---
git show "$COMMIT:LICENSE" >"$TMP/LICENSE"
git show "$COMMIT:docs/khairan-server.example.toml" >"$TMP/config.example.toml"
git show "$COMMIT:deploy/khairan-server.service" >"$TMP/khairan-server.service"

# check_archive ARCH MACHINE: exactly the expected files, the tag's copies, a binary for ARCH.
check_archive() {
    name="khairan-server-$VERSION-linux-$1"
    archive="$TMP/files/$name.tar.gz"
    tar -tzf "$archive" | sed 's|/$||' | LC_ALL=C sort >"$TMP/names" || fail "$name.tar.gz cannot be read."
    printf '%s\n' "$name" "$name/LICENSE" "$name/THIRD-PARTY-NOTICES.txt" "$name/config.example.toml" \
        "$name/khairan-server" "$name/khairan-server.service" | LC_ALL=C sort >"$TMP/expected"
    cmp -s "$TMP/names" "$TMP/expected" || fail "$name.tar.gz does not hold the expected files:
$(cat "$TMP/names")"
    # No link and no special file.
    if tar -tvzf "$archive" | grep -qv '^[-d]'; then fail "$name.tar.gz holds something else than files."; fi
    mkdir -p "$TMP/archive-$1"
    tar -xzf "$archive" -C "$TMP/archive-$1"
    for f in LICENSE config.example.toml khairan-server.service; do
        cmp -s "$TMP/$f" "$TMP/archive-$1/$name/$f" || fail "$f of $name.tar.gz is not the one of $TAG."
    done
    [ -s "$TMP/archive-$1/$name/THIRD-PARTY-NOTICES.txt" ] || fail "$name.tar.gz has empty notices."
    binary="$TMP/archive-$1/$name/khairan-server"
    # ELF, 64 bits, little-endian; then the machine, at offset 18.
    [ "$(od -An -tx1 -N6 "$binary" | tr -d ' \n')" = 7f454c460201 ] || fail "the binary of $name.tar.gz is not a Linux program."
    [ "$(od -An -tx1 -j18 -N2 "$binary" | tr -d ' \n')" = "$2" ] || fail "the binary of $name.tar.gz is not for $1."
    LC_ALL=C grep -qa '<div id="app">' "$binary" || fail "the binary of $name.tar.gz holds no web pages."
    cp "$binary" "$TMP/binary-$1"
    cp "$TMP/archive-$1/$name/THIRD-PARTY-NOTICES.txt" "$TMP/notices-$1"
}
check_archive amd64 3e00
check_archive arm64 b700
say "Archives OK."

# blob DIGEST: the file of the image's layout that holds it.
blob() {
    printf '%s\n' "$1" | grep -Eq '^sha256:[0-9a-f]{64}$' || fail "the image names a digest that is none: $1"
    [ -f "$TMP/image/blobs/sha256/${1#sha256:}" ] || fail "the image lacks $1."
    printf '%s\n' "$TMP/image/blobs/sha256/${1#sha256:}"
}

# check_image: an index of the two architectures, each holding the archive's binary and nothing
# else. Sets DIGEST, what a registry will call it.
check_image() {
    mkdir "$TMP/image"
    tar -tf "$TMP/files/$IMAGE_TAR" >"$TMP/names" || fail "$IMAGE_TAR cannot be read."
    if grep -Evx 'blobs/|blobs/sha256/|blobs/sha256/[0-9a-f]{64}|index\.json|oci-layout' "$TMP/names"; then
        fail "$IMAGE_TAR is not an OCI layout."
    fi
    if tar -tvf "$TMP/files/$IMAGE_TAR" | grep -qv '^[-d]'; then fail "$IMAGE_TAR holds something else than files."; fi
    tar -xf "$TMP/files/$IMAGE_TAR" -C "$TMP/image"
    for f in "$TMP"/image/blobs/sha256/*; do
        [ "$(sha256 "$f")" = "$(basename "$f")" ] || fail "$IMAGE_TAR: a blob is not what its name says."
    done
    DIGEST=$(jq -r 'if (.manifests | length) == 1 then .manifests[0].digest else "" end' "$TMP/image/index.json")
    index=$(blob "$DIGEST")
    [ "$(jq -r '[.manifests[].platform | .os + "/" + .architecture] | sort | join(" ")' "$index")" = "linux/amd64 linux/arm64" ] \
        || fail "$IMAGE_TAR is not an image of amd64 and arm64 only."
    for arch in amd64 arm64; do
        manifest=$(blob "$(jq -r --arg a "$arch" '.manifests[] | select(.platform.architecture == $a) | .digest' "$index")")
        config=$(blob "$(jq -r .config.digest "$manifest")")
        [ "$(jq -r '[.architecture, .config.User, (.config.Entrypoint | join(" "))] | join("|")' "$config")" = "$arch|65532:65532|/khairan-server" ] \
            || fail "$IMAGE_TAR ($arch): not the user or the program the image must start."
        root="$TMP/rootfs-$arch"
        mkdir "$root"
        jq -r '.layers[].digest' "$manifest" >"$TMP/layers"
        while read -r layer; do
            layer=$(blob "$layer")
            if tar -tvzf "$layer" | grep -qv '^[-d]'; then fail "$IMAGE_TAR ($arch) holds a link or a special file."; fi
            tar -tzf "$layer" >"$TMP/names" || fail "$IMAGE_TAR ($arch): a layer cannot be read."
            if grep -Eq '(^|/)\.\.(/|$)|^/' "$TMP/names"; then fail "$IMAGE_TAR ($arch) names a path outside itself."; fi
            tar -xzf "$layer" -C "$root"
        done <"$TMP/layers"
        files=$(cd "$root" && find . -type f | LC_ALL=C sort | tr '\n' ' ')
        [ "$files" = "./LICENSE ./THIRD-PARTY-NOTICES.txt ./khairan-server " ] || fail "$IMAGE_TAR ($arch) holds: $files"
        cmp -s "$root/khairan-server" "$TMP/binary-$arch" || fail "the image's binary ($arch) is not the archive's."
        cmp -s "$root/LICENSE" "$TMP/LICENSE" || fail "the image's LICENSE ($arch) is not the one of $TAG."
        cmp -s "$root/THIRD-PARTY-NOTICES.txt" "$TMP/notices-$arch" || fail "the image's notices ($arch) are not the archive's."
        chmod -R u+w "$root"
    done
}
check_image
say "Image OK: $DIGEST"

for f in $SBOMS; do
    jq -e --arg v "$VERSION" '.bomFormat == "CycloneDX" and .metadata.component.version == $v and (.components | length) > 0' \
        "$TMP/files/$f" >/dev/null || fail "$f is not the list of components of $VERSION."
done

# remote_digest REFERENCE: the digest of what the registry holds under it; fails when it has nothing.
remote_digest() {
    skopeo inspect --raw "docker://$1" >"$TMP/manifest" 2>/dev/null || return 1
    printf 'sha256:%s\n' "$(sha256 "$TMP/manifest")"
}
TAGGED=""
if [ -z "$TRIAL" ] && TAGGED=$(remote_digest "$IMAGE:$VERSION"); then
    [ "$TAGGED" = "$DIGEST" ] || fail "$IMAGE:$VERSION is already another image ($TAGGED): nothing was signed or pushed."
fi

# --- 5. SHA256SUMS, signed. ---
# The last line is the image's digest, under its name in the registry: `sha256sum -c
# --ignore-missing` passes over it, and it is what an operator writes after "@sha256:".
: >"$TMP/SHA256SUMS"
for f in $SIGNED_FILES; do
    printf '%s  %s\n' "$(sha256 "$TMP/files/$f")" "$f" >>"$TMP/SHA256SUMS"
done
printf '%s  %s\n' "${DIGEST#sha256:}" "$IMAGE:$VERSION" >>"$TMP/SHA256SUMS"
say ""
say "SHA256SUMS for khairan-server $VERSION:"
sed 's/^/  /' "$TMP/SHA256SUMS"

sign() {
    ssh-keygen -Y sign -q -f "$1" -n "$NAMESPACE" "$TMP/SHA256SUMS" </dev/null \
        || fail "signing failed (key unlocked, or in the SSH agent?)."
}

if [ -n "$TRIAL" ]; then
    ssh-keygen -q -t ed25519 -N '' -C trial -f "$TMP/trial-key"
    printf 'trial@localhost namespaces="%s" %s\n' "$NAMESPACE" "$(cut -d' ' -f1,2 "$TMP/trial-key.pub")" >"$TMP/trial-signers"
    sign "$TMP/trial-key"
    signed_by "$TMP/trial-signers" "$TMP/SHA256SUMS" "$TMP/SHA256SUMS.sig" || fail "the trial signature does not verify."
    cp "$TMP/SHA256SUMS" "$TMP/SHA256SUMS.sig" "$TRIAL/"
    cp "$TMP/trial-signers" "$TRIAL/trial-signers"
    say ""
    say "Trial done: every check passed. SHA256SUMS and its signature by a throwaway key are in $TRIAL."
    say "Nothing was sent. A release would push $IMAGE@$DIGEST, publish $TAG and tag the image $VERSION."
    exit 0
fi

# A signature an earlier run left, of these very sums, is kept.
if [ -f "$TMP/files/SHA256SUMS" ] && [ -f "$TMP/files/SHA256SUMS.sig" ] \
    && cmp -s "$TMP/files/SHA256SUMS" "$TMP/SHA256SUMS" \
    && signed_by "$TMP/release-signers" "$TMP/SHA256SUMS" "$TMP/files/SHA256SUMS.sig"; then
    say "The release already holds these sums, signed by a release key."
else
    [ "$DRAFT" = true ] || fail "$TAG is published and its SHA256SUMS is not the signed one of these files: do not use it."
    if [ -z "$KEY" ]; then
        KEY=$(git config --get user.signingkey || true)
        [ -n "$KEY" ] || fail "no key: pass --key, set KHAIRAN_RELEASE_KEY, or git config user.signingkey."
    fi
    # A literal public key (`key::ssh-...`) goes to a file: ssh-keygen then signs with the agent.
    case "$KEY" in
        key::*) printf '%s\n' "${KEY#key::}" >"$TMP/key.pub"; KEY="$TMP/key.pub" ;;
        ssh-* | sk-ssh-* | ecdsa-* | sk-ecdsa-*) printf '%s\n' "$KEY" >"$TMP/key.pub"; KEY="$TMP/key.pub" ;;
        \~/*) KEY="$HOME/${KEY#\~/}" ;;
    esac
    [ -f "$KEY" ] || fail "key not found: $KEY"
    say "Signing with $KEY (namespace $NAMESPACE)..."
    sign "$KEY"
    signed_by "$TMP/release-signers" "$TMP/SHA256SUMS" "$TMP/SHA256SUMS.sig" \
        || fail "the signature matches no key of release-signers: wrong key? Nothing was uploaded."
    say "Signature OK."
    gh release upload "$TAG" -R "$REPO" --clobber "$TMP/SHA256SUMS" "$TMP/SHA256SUMS.sig" \
        || fail "the upload failed: run again."
    say "SHA256SUMS and SHA256SUMS.sig are on the draft."
fi

# --- 6. The image, then the release. ---
if [ "$DRAFT" != true ] && [ "$TAGGED" = "$DIGEST" ]; then
    say "khairan-server $VERSION is published and $IMAGE:$VERSION is this image: nothing left to do."
    exit 0
fi

say ""
if [ "$DRAFT" = true ]; then
    printf 'Push the image and publish khairan-server %s now? [y/N] ' "$VERSION"
else
    printf 'khairan-server %s is published. Push and tag its image now? [y/N] ' "$VERSION"
fi
read -r answer || answer=""
case "$answer" in
    y | Y | yes | o | O | oui) ;;
    *) say ""; say "Nothing pushed or published. Run again when ready."; exit 0 ;;
esac

# copy FROM TO: every architecture, byte for byte. The source was checked above, so skopeo's own
# signature policy, which depends on the computer, is left aside.
copy() {
    skopeo copy --insecure-policy --all --preserve-digests "$1" "$2" \
        || fail "skopeo failed (logged in? gh auth token | skopeo login ghcr.io -u <user> --password-stdin). Run again."
}
say "Pushing $IMAGE@$DIGEST..."
copy "oci-archive:$TMP/files/$IMAGE_TAR" "docker://$IMAGE@$DIGEST"
[ "$(remote_digest "$IMAGE@$DIGEST")" = "$DIGEST" ] || fail "the registry does not hold $IMAGE@$DIGEST: run again."
if [ "$DRAFT" = true ]; then
    gh release edit "$TAG" -R "$REPO" --draft=false >/dev/null || fail "publishing failed: run again."
    say "Published: https://github.com/$REPO/releases/tag/$TAG"
fi
copy "docker://$IMAGE@$DIGEST" "docker://$IMAGE:$VERSION"
[ "$(remote_digest "$IMAGE:$VERSION")" = "$DIGEST" ] || fail "$IMAGE:$VERSION is not $DIGEST: run again."
say "Image: $IMAGE:$VERSION ($DIGEST)"
if [ "$(gh api "repos/$REPO/releases/tags/$TAG" --jq .immutable 2>/dev/null || true)" != true ]; then
    say "Warning: GitHub does not say this release is immutable: turn immutable releases on (RELEASING.md)."
fi
say "khairan-server $VERSION is out."
