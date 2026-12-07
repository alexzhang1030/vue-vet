# Run the patch verifier without Cargo

The separate **Patch verifier artifact** GitHub Actions workflow builds
`vue-vet` with the experimental patch-verification feature for **Linux
x86_64 with glibc** (Ubuntu 24.04 runner). It does not publish to npm and it
does not change what `npx vue-vet` runs. If the artifact is unavailable, the
[pinned source build](json-output.md#patch-level-tracking-verification) remains
the fallback.

1. Open a successful **Patch verifier artifact** run for a reviewed Vue Vet
   commit, not a mutable PR number or branch. In the producer job summary, copy
   its full build revision, artifact ID, and ZIP SHA-256. Pin those values
   together in your CI configuration. The ZIP checksum must come from this
   reviewed run summary, not from inside a downloaded archive.
2. Provide `VUE_VET_ACTIONS_TOKEN` as a secret with **Actions: read** access to
   `alexzhang1030/vue-vet`, even though the repository is public. A different
   repository's default `GITHUB_TOKEN` is not a cross-repository credential.
   Do not give this secret to untrusted PR jobs. Artifacts expire after 14 days;
   adopt a new reviewed artifact (or build from pinned source) when one expires.
3. Copy this recipe into your job or save it as
   `run-vue-vet-patch-verifier.sh`. Set `VUE_VET_REVISION`,
   `VUE_VET_ARTIFACT_ID`, and `VUE_VET_ZIP_SHA256` to your reviewed pins.
   Run `bash run-vue-vet-patch-verifier.sh ./base ./head` (Bash, curl, unzip,
   and coreutils are required; Rust and Node are not).

<!-- patch-verifier-consumer -->
```bash
#!/usr/bin/env bash
(
  set -eu
  fail() { printf 'vue-vet artifact: %s\n' "$*" >&2; exit 3; }
  [[ $# == 2 ]] || fail "usage: $0 BASE_DIR HEAD_DIR"
  [[ $(uname -sm) == 'Linux x86_64' ]] || fail "requires Linux x86_64 with glibc"
  [[ ${VUE_VET_ARTIFACT_ID:-} =~ ^[0-9]+$ ]] || fail "set the pinned artifact ID"
  [[ ${VUE_VET_REVISION:-} =~ ^[0-9a-f]{40}$ ]] || fail "set the full build revision"
  [[ ${VUE_VET_ZIP_SHA256:-} =~ ^[0-9a-f]{64}$ ]] || fail "set the pinned ZIP SHA-256"
  [[ -n ${VUE_VET_ACTIONS_TOKEN:-} ]] || fail "set an Actions: read token"
  scratch=$(mktemp -d) || fail "could not create temporary directory"
  trap 'rm -rf -- "$scratch"' EXIT
  printf 'Authorization: Bearer %s\n' "$VUE_VET_ACTIONS_TOKEN" |
    curl --disable --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
      --connect-timeout 10 --max-time 25 --header @- --output "$scratch/artifact.zip" \
      "https://api.github.com/repos/alexzhang1030/vue-vet/actions/artifacts/$VUE_VET_ARTIFACT_ID/zip" ||
    fail "artifact download failed (check access and expiry)"
  unset VUE_VET_ACTIONS_TOKEN GH_TOKEN GITHUB_TOKEN
  (cd "$scratch"; printf '%s  artifact.zip\n' "$VUE_VET_ZIP_SHA256" | sha256sum --check --status) ||
    fail "ZIP SHA-256 mismatch"
  revision=$(unzip -p "$scratch/artifact.zip" REVISION) || fail "missing artifact revision"
  [[ $revision == "$VUE_VET_REVISION" ]] || fail "build revision mismatch"
  unzip -p "$scratch/artifact.zip" vue-vet-patch-verifier >"$scratch/vue-vet" ||
    fail "missing verifier executable"
  chmod 0700 "$scratch/vue-vet" || fail "could not prepare the verifier"
  status=0
  "$scratch/vue-vet" "$2" --verify-reactivity-before "$1" --format json || status=$?
  (( status <= 2 )) || fail "verifier could not run (exit $status); check runtime compatibility"
  exit "$status"
)
```
<!-- /patch-verifier-consumer -->

The agent points it at two existing directories. A detached base worktree and
the live head worktree are enough: untracked sources in the head are included.
The recipe prints only the verifier's JSON to stdout; it preserves exit **0**
(unchanged within the static model), **1** (proved tracking change), or **2**
(inconclusive). The recipe's own failures, such as expiration, download errors,
or pin mismatches, use **3** with an error on stderr instead of a verdict.
An incompatible Linux runtime may fail to load the executable; use a
compatible runner or the source build.
