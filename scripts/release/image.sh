#!/bin/sh
# The image of both architectures, as an OCI archive: built, never pushed. It needs
# target/image/{amd64,arm64}/{khairan-server,THIRD-PARTY-NOTICES.txt} (release.yml puts them
# there) and a BuildKit builder that can export (docker buildx create). The Dockerfile runs
# nothing, so no emulator is needed for the other architecture.
#
#   scripts/release/image.sh VERSION OUTFILE.tar
set -eu

version=${1:?usage: scripts/release/image.sh VERSION OUTFILE.tar}
out=${2:?usage: scripts/release/image.sh VERSION OUTFILE.tar}
case "$out" in /*) ;; *) out="$(pwd)/$out" ;; esac
cd "$(dirname "$0")/../.."
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH

# No --push anywhere: publishing is scripts/sign-release.sh's, on the maintainer's computer. The
# builder's own attestations are left out of the index: provenance is attested by the workflow.
docker buildx build --no-cache \
    --platform linux/amd64,linux/arm64 \
    --provenance=false --sbom=false \
    --label "org.opencontainers.image.source=https://github.com/khairan-app/khairan-server" \
    --label "org.opencontainers.image.version=$version" \
    --label "org.opencontainers.image.revision=$(git rev-parse HEAD)" \
    --output "type=oci,dest=$out,rewrite-timestamp=true" \
    .
