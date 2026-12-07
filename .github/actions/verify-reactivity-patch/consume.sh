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
      --connect-timeout 10 --max-time 25 --max-filesize 33554432 --header @- --output "$scratch/artifact.zip" \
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
  "$scratch/vue-vet" "$2" --verify-reactivity-before "$1" --format json --no-cache || status=$?
  (( status <= 2 )) || fail "verifier could not run (exit $status); check runtime compatibility"
  exit "$status"
)
