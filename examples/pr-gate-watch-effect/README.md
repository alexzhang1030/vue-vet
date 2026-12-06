# Reject a reported Vue watcher regression in PRs

[Vue core issue #2093](https://github.com/vuejs/core/issues/2093) reports that
changing a counter does not rerun a `watchEffect` when its tracked read is in
asynchronous work. The [Vue guide](https://vuejs.org/guide/essentials/watchers.html#watcheffect)
explains the mechanism: `watchEffect` tracks reads during synchronous
execution; a read after the first `await` is not tracked.

This case is an original reduction of that reported symptom, not a copy of
the linked CodePen, a Vue core regression claim, or a replay of a historical
upstream patch. It runs the actual scanned module against pinned Vue 3.5.26.
The fix reads the ref before awaiting, so the effect tracks changes even
though updating the visible result is asynchronous.

## Run the evidence

On Linux with Git, Node 22+ and npm:

```sh
cd examples/pr-gate-watch-effect
npm ci --ignore-scripts
node demo.mjs
# Optional: also run the literal GitHub Actions shell block locally.
node demo.mjs --workflow
# Optional: test a different built CLI against the same locked Vue runtime.
VUE_VET_BIN=/absolute/path/to/vue-vet node demo.mjs
```

The fixed versions in the npm lock are Vue 3.5.26 and published
`@vue-vet/cli@0.1.24`. The same demo is also tested with a locked Rust build
from [Vue Vet main at 88421c2](https://github.com/alexzhang1030/vue-vet/commit/88421c215e21f7e933dc96f0d6ef0acdd3630b61).
The demo creates an isolated Git repo and checks SHA-256 digests for all
three original source snapshots before evaluating them.

| Candidate revision | Runtime after count goes from 0 to 1 | Gate |
| --- | --- | --- |
| Accepted synchronous version | Visible value becomes 1 | 0 |
| Benign copy edit | Visible value becomes 1 | 0 |
| Post-await source read | Visible value stays 0 | 1, one diagnosis at `src/counter.js:8` |
| Same regression with a baseline regenerated in the candidate | Same regression | 1, base baseline is used |
| Source read moved before the await | Visible value becomes 1 | 0 |
| Syntax error prevents a complete scan | Not evaluated | 2, gate fails closed |

The baseline contains one separate existing warning. It is not shown in the PR
summary. The diagnosis is
`vue-vet/reactivity/no-after-await-watch-effect-dependency`, not a score
threshold or severity claim about the downstream application.

## Adopt the check in your own repo

1. Decide which findings you already accept. From the trusted default branch
   run the pinned CLI with `--write-baseline vue-vet-baseline.json`, review the
   result, and commit it. Do not automatically regenerate it in PR CI.
2. Copy [gate.mjs](./gate.mjs) to `scripts/vue-vet-gate.mjs` and
   [workflow.example.yml](./workflow.example.yml) to
   `.github/workflows/vue-vet.yml`. Merge this setup into the default branch
   before requiring its check. It fetches the PR base, loads the gate and
   baseline from that commit, then scans the candidate. It uses
   `pull_request` with a read-only token and no secrets. It installs only the
   pinned CLI, from outside the candidate worktree, and does not execute the
   candidate project's dependency scripts. If your own project needs package
   resolution or generated Vue/Nuxt inputs, add the preparation your existing
   untrusted-PR policy allows and verify coverage before requiring the check.
3. On a trial PR, verify GitHub displays the expected check. Make it required
   only once you are happy with config, exposure and runtime cost. Require
   review for edits to the workflow, gate, Vue Vet configuration and accepted
   baseline. The sample prevents a candidate's baseline edit from silently
   exempting its findings; it is not a security boundary against changes to
   the workflow or candidate configuration. Use an organization-enforced
   workflow if that trust boundary is required.

This gate performs a full scan against a reviewed baseline, intentionally
without `--diff`. Diff-scoped inference is more limited; see the
[scope and fallbacks](../../docs/cache-baseline-diff.md#diff-mode) before using
it to decide pass/fail.
