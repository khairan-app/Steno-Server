# Releasing a version

A version is a **signed tag** `vX.Y.Z` on `main`. The **Release** workflow
([`release.yml`](.github/workflows/release.yml)) builds it and leaves a **draft**. The maintainer
checks, signs and publishes it from their own computer
([`scripts/sign-release.sh`](scripts/sign-release.sh)): **the release key never goes to GitHub**,
and nothing is published or pushed to a registry before it has signed.

A release holds the static binaries of x86-64 and arm64 (an archive each), the image of both as an
OCI archive, the lists of components, the provenance attestation, and `SHA256SUMS` with its
signature. The signed `SHA256SUMS` also gives the image's digest.

**Why the image waits in the draft.** An image can be pulled as soon as it is in a registry, signed
or not. So the workflow pushes none: it keeps it as a file of the draft, and the signing script
pushes it, by its digest, once that digest is signed. The registry never holds an image of this
project that the maintainer has not signed.

## Before the first release

Nothing can be released until these are settled:

- [x] **The licence's notice** ([#15](https://github.com/khairan-app/khairan-server/issues/15)): the licensor is
  Amine Telli (Nakile Solutions), in the line `Required Notice: Copyright` of `LICENSE` and `README.md`. The signing script
  refuses to go on without it.
- [ ] **Threat model review and `SECURITY.md`**
  ([#54](https://github.com/khairan-app/khairan-server/issues/54)), with the versions that receive
  security fixes.
- [ ] **A pre-release with a call for review**, « not for real data », before the first version
  ([#93](https://github.com/khairan-app/khairan-server/issues/93)). No independent review is paid for:
  `SECURITY.md` says that none took place, until one does. The pre-release needs the rest of this list first.
- [ ] **Something to release**: the app cannot share a meeting yet. The server takes one through its API; the sharing of a
  project and the move of a meeting remain. The upload and its checks
  ([#39](https://github.com/khairan-app/khairan-server/issues/39),
  [#42](https://github.com/khairan-app/khairan-server/issues/42),
  [#43](https://github.com/khairan-app/khairan-server/issues/43),
  [#49](https://github.com/khairan-app/khairan-server/issues/49)) and the app's side of them
  ([#50](https://github.com/khairan-app/khairan-server/issues/50),
  [#51](https://github.com/khairan-app/khairan-server/issues/51),
  [#52](https://github.com/khairan-app/khairan-server/issues/52),
  [#53](https://github.com/khairan-app/khairan-server/issues/53)).
- [ ] The rest of the milestone
  [1 · Server, sign-in, projects, sharing, sync](https://github.com/khairan-app/khairan-server/milestone/1),
  closed or moved, and the open P1 decisions that touch a guarantee
  ([label `decision`](https://github.com/khairan-app/khairan-server/labels/decision)).
- [ ] What the company that hosts the server must tell its employees
  ([#99](https://github.com/khairan-app/khairan-server/issues/99)), and how it learns of a fix
  ([#97](https://github.com/khairan-app/khairan-server/issues/97)).
- [ ] The settings below, done once.

## Settings, once

1. **Immutable releases**: Settings → General → Releases → *Enable release immutability*.
2. **Tags** that only administrators create, move or delete:
   `gh api -X POST repos/khairan-app/khairan-server/rulesets --input .github/rulesets/tags.json`
3. **On your computer**: `git`, `gh`, `ssh-keygen`, `jq`, `skopeo` (`brew install skopeo`), the
   release key (in the SSH agent or as a file), and a `gh` token that may push packages:
   ```sh
   gh auth refresh --scopes write:packages
   gh auth token | skopeo login ghcr.io --username <your GitHub login> --password-stdin
   ```
4. **The registry**, after the first push creates the package (it is private then): in its
   settings, make it **public**, link it to this repository, and turn off *Inherit access from
   source repository*, so that no workflow of the repository can push to it.

## Each release

1. On a branch, change the version, then open a pull request and merge it once CI is green:
   ```sh
   scripts/bump-version.sh 1.0.0
   git commit -am "Version 1.0.0"
   ```
2. Rehearse if the pipeline changed: a pull request that touches it runs it dry, and its files can
   be checked with a throwaway key, without GitHub or a registry:
   ```sh
   gh run download <run id> -R khairan-app/khairan-server -D /tmp/dry -p 'dist-*-first' -p dist-image
   mkdir /tmp/trial && mv /tmp/dry/*/* /tmp/trial/
   scripts/sign-release.sh 1.0.0 --trial /tmp/trial
   ```
3. Tag `main`, signed with the release key, and push the tag:
   ```sh
   git checkout main && git pull
   git tag -s v1.0.0 -m "khairan-server 1.0.0"
   git push origin v1.0.0
   ```
4. Wait for the **Release** workflow: it ends on a draft. A failed job leaves nothing published;
   re-run the failed jobs.
5. Read the draft's notes. They say plainly when the version fixes a vulnerability, and what an
   update changes in the database.
6. Sign, push the image and publish:
   ```sh
   scripts/sign-release.sh 1.0.0
   ```
   It asks before anything leaves. Run it again after any failure: it keeps what is done.
7. Check as an operator does ([`docs/operating.md`](docs/operating.md), Check what you download),
   and pull the image by its digest.
8. In a pull request, write the digest in [`deploy/compose.yaml`](deploy/compose.yaml)
   (`image: ghcr.io/khairan-app/khairan-server@sha256:…`), and take out of the documentation what
   says there is no release. CI's `image-test.sh` builds its own image: give it that name there.

## Rules

- A published tag is never moved or deleted: if something is wrong, release the next version.
- `X.Y.Z` versions only. A tag with a suffix starts nothing.
- There is no guaranteed time to fix anything, and no release note promises one.
- The keys are those of [`release-signers`](release-signers), the application's release key. The
  workflow and the script read them from `main`. To change keys, add the new one on `main` (the
  application's file first: the script refuses a key it does not hold), and tell operators, who
  check with that file.
- The builder of the image and the test registry are pinned by digest in the workflows
  (`moby/buildkit`, `registry`): Dependabot does not update them.
