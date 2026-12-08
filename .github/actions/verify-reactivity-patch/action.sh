#!/usr/bin/env bash
set -euo pipefail
umask 077

finish() {
  printf 'exit-code=%s\nverdict=%s\nreport-path=%s\n' "$1" "$2" "${3:-}" >> "$GITHUB_OUTPUT"
  exit "$1"
}
fail() {
  printf 'vue-vet action: %s\n' "$*" >&2
  finish 3 error
}

case "${GITHUB_EVENT_NAME:-}" in
  pull_request_target) fail "pull_request_target is not supported" ;;
  pull_request)
    jq -e --arg repo "$GITHUB_REPOSITORY" '.pull_request.head.repo.full_name == $repo' \
      "$GITHUB_EVENT_PATH" >/dev/null || fail "fork pull requests cannot use artifact credentials"
    ;;
esac

[[ -n ${VUE_VET_BASE:-} && -n ${VUE_VET_HEAD:-} ]] || fail "base and head directories are required"
[[ -d ${RUNNER_TEMP:-} && $RUNNER_TEMP != *$'\n'* && $RUNNER_TEMP != *$'\r'* ]] ||
  fail "missing or invalid runner temporary directory"
report=$(mktemp "$RUNNER_TEMP/vue-vet-report.XXXXXXXX.json") ||
  fail "could not create the report file"
status=0
# Bash uses 1024-byte blocks here. Keep report size bounded independently of the download.
(ulimit -f 65536 || exit 3; bash "$GITHUB_ACTION_PATH/consume.sh" "$VUE_VET_BASE" "$VUE_VET_HEAD") >"$report" ||
  status=$?
unset VUE_VET_ACTIONS_TOKEN GH_TOKEN GITHUB_TOKEN
case "$status" in
  0) verdict=unchanged_within_model ;;
  1) verdict=changed ;;
  2) verdict=unknown ;;
  *) rm -f -- "$report"; fail "artifact could not be consumed" ;;
esac
if ! jq -e -s --arg verdict "$verdict" '
  length == 1 and (.[0] | .schema_version == 1 and .status == $verdict and
    (.model_complete | type) == "boolean" and (.truncated | type) == "boolean" and
    (.scopes | type) == "array")
' "$report" >/dev/null; then
  rm -f -- "$report"
  fail "verifier did not return a valid patch verdict"
fi
finish "$status" "$verdict" "$report"
