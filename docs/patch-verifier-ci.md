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
3. Provide the reviewed pins to the composite action below. For the standalone
   command, set `VUE_VET_REVISION`, `VUE_VET_ARTIFACT_ID`, and
   `VUE_VET_ZIP_SHA256` to the same values. Bash, curl, unzip, and coreutils
   are required (the action also uses jq); Rust and Node are not.

## Composite action

Pin the action itself to a reviewed full commit SHA as well as pinning the
artifact. Set `actions-token` to an existing read credential for the producer
repository. Use the default step failure to gate a CI job:

```yaml
- name: Verify changed Vue tracking scopes
  id: tracking
  uses: alexzhang1030/vue-vet/.github/actions/verify-reactivity-patch@<reviewed-full-action-sha>
  with:
    base: ./base
    head: ./head
    artifact-id: '<exact-artifact-id>'
    producer-revision: '<full-producer-commit>'
    zip-sha256: '<ZIP-SHA-256-from-the-reviewed-run>'
    actions-token: ${{ secrets.VUE_VET_ACTIONS_READ }}
```

The action exposes `exit-code` and `verdict`; it succeeds only for
`0` / `unchanged_within_model`. `1` / `changed` and `2` / `unknown` also
return the full original JSON at the private runner-local `report-path` but
fail the action step. For example, a later step using `if: always()` can
read those outputs; do not use `continue-on-error` as a pass without explicitly
checking the verdict. `3` / `error` means artifact transport/validation or
tool operation failed, with no verifier verdict or report path. JSON reports
are limited to 64 MiB. The action accepts no fork PR or `pull_request_target`
execution; expose consumer credentials only to trusted jobs anyway.

## Standalone command

To run outside Actions, copy the
[small standalone script](../.github/actions/verify-reactivity-patch/consume.sh)
from your reviewed, pinned Vue Vet checkout. It is the same consumer the
action uses; the command does not fetch or run an install script:

```sh
bash ./consume.sh ./base ./head
```


The agent points it at two existing directories. A detached base worktree and
the live head worktree are enough: untracked sources in the head are included.
The recipe prints only the verifier's JSON to stdout; it preserves exit **0**
(unchanged within the static model), **1** (proved tracking change), or **2**
(inconclusive). The recipe's own failures, such as expiration, download errors,
or pin mismatches, use **3** with an error on stderr instead of a verdict.
An incompatible Linux runtime may fail to load the executable; use a
compatible runner or the source build.
