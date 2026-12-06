# Vue Vet

**Vet your Vue.**

Vue Vet is a Rust-native health check for Vue and Nuxt codebases. It aims to
combine project-level diagnostics, an actionable score, diff-aware CI, and
conservative fixes without routing Vue source through JavaScript.

The project is an early local-doctor implementation. Today it:

- discovers `.vue` files while respecting `.gitignore`;
- parses every SFC with Vize;
- analyzes JavaScript, TypeScript, JSX, and TSX in both Vue script blocks with Oxc;
- runs file rules and practice recommendations, project-graph rules, and an
  opt-in Vapor migration assessment, with original-source locations — see
  [the rule catalog](docs/rules/README.md) or `vue-vet --list-rules` for the
  current inventory (`tracer` tier is the reactivity-graph differentiator;
  `parity` is Essential completeness, not the product moat);
- supports strict versioned configuration, presets, severity overrides, path
  filters, and scoped suppressions;
- builds a deterministic Vue/Nuxt project graph with initial cross-file findings;
- emits human-readable, JSON v1, SARIF 2.1.0, or GitHub Actions annotation output;
- previews explicitly safe edits and atomically applies the supported
  single-file fixes before a fresh rescan;
- returns a CI-friendly exit code and a deterministic score.

## Install

```bash
npm install -D @vue-vet/cli
npx vue-vet .
```

Prebuilt binaries cover Linux/macOS/Windows x64 and Linux/macOS arm64 via
`@vue-vet/{os}-{arch}` optional dependencies. See
[install docs](docs/install.md) for GitHub Release archives, checksums,
[pkg.pr.new](https://github.com/stackblitz-labs/pkg.pr.new) PR previews, and
source builds.

[![pkg.pr.new](https://pkg.pr.new/badge/alexzhang1030/vue-vet)](https://pkg.pr.new/~/alexzhang1030/vue-vet)

## Try it

From a source checkout (`just setup` first):

```bash
just vet .
just vet . --format json
just vet . --format sarif > vue-vet.sarif
just vet . --format github
just vet fixtures/projects/basic --deny-warnings
just vet fixtures/projects/nuxt-graph --print-graph
just vet . --cache-stats
just vet . --write-baseline vue-vet-baseline.json
just vet . --baseline vue-vet-baseline.json --diff main
just vet src/App.vue --fix-dry-run --format json
just vet src/App.vue --fix-safe
```

For measured activity after a real interaction, try the experimental
[opt-in Vue runtime tracer](runtime/reactivity-tracer/README.md). It uses Vue
development hooks and does not change static analysis or CI results.

## Configuration

Vue Vet discovers `vue-vet.toml` at the scan root. Use `--config <file>` to
select another file or `--print-config` to inspect the deterministic effective
configuration.

```toml
version = 1
preset = "recommended"
practice = "on"
assessment = "off"
include = ["src/**/*.vue"]
exclude = ["src/generated/**"]

[rules]
"vue-vet/security/no-v-html" = "error"
"vue-vet/accessibility/no-autofocus" = "off"
```

**Version compatibility:** `--ignore-test` and the `ignore_test` config key
are not available in v0.1.24 or earlier. For those releases, use the
[tagged documentation](https://github.com/alexzhang1030/vue-vet/tree/v0.1.24#configuration)
and add test-file patterns to `exclude` if needed.

`--ignore-test` skips `.js`, `.ts`, and `.tsx` files named `*.test.*` or
`*.spec.*`. The flag alone means true. A value uses the usual boolish words
(`yes`/`no`, `on`/`off`, `true`/`false`, `1`/`0`). The same switch in
`vue-vet.toml` is `ignore_test`. Off by default. Other boolean flags
(`--deny-warnings`, `--no-cache`, `--fix-safe`, and the rest) take the same words.

`practice` defaults to on. It takes the same boolish words as the flags
(`yes`/`no`, `on`/`off`, `true`/`false`, `1`/`0`). When off, ecosystem practice suggestions
(`category: practice`) are dropped before scoring and reporting; individual
practice rule IDs can still be toggled under `[rules]` when practice is on.
`assessment` is `off` (default) or `vapor`. When `vapor`, the opt-in
`vapor-migration` group (`category: migration`) is enabled; it never affects
score or the default exit code. `--group vapor-migration` is the CLI equivalent.
Individual migration IDs can also be set under `[rules]`.
Levels are `off`, `info`, `warning`, and `error`. Unknown fields, rule IDs,
values, and future versions fail before scanning. Deleted historical IDs are
listed in [removed rule IDs](docs/rules/removed-ids.md); remove those keys from
`[rules]`. Scoped exceptions work in
Vue template and script comments:

```vue
<!-- vue-vet-disable-next-line vue-vet/security/no-v-html -->
<div v-html="reviewedHtml" />
```

Unused suppressions are reported so temporary exceptions do not become dead
configuration.

Exit codes are `0` for a passing scan, `1` when diagnostics cross the configured
threshold, and `2` for an operational failure.

## Machine-readable output

`--format json` emits a versioned top-level object. The initial contract uses
`"schema_version": 1` with deterministic finding IDs, normalized paths, exact
scan coverage, completeness metadata, and optional safe edit previews. Consumers
must reject unsupported schema versions instead of guessing. Field ordering is
not part of the contract.
See [the JSON output contract](docs/json-output.md) for compatibility rules.

`--format sarif` emits SARIF 2.1.0 with stable fingerprints and repository-relative
source locations. `--format github` emits escaped GitHub Actions workflow commands.
See [the SARIF and GitHub annotations guide](docs/sarif-github.md) for integration
and security details.

## Architecture

```text
vue-vet CLI          configuration, output, exit policy
      |
vue_vet_session      input snapshots, incremental state, orchestration
      |
vue_vet_vize/oxc     Vize template facts + one-pass Oxc module facts
      |
vue_vet_reactivity  local and cross-module reactive dependency graphs
      |
vue_vet_plugins      compile-time ecosystem API bags (Nuxt, vue-i18n, …)
      |
vue_vet_project      deterministic Vue/Nuxt graph and cross-file findings
      |
vue_vet_rules        deterministic high-confidence rule registry
      |
vue_vet_rule_query   shared fact queries for rules (blocks, after-await, guards)
      |
vue_vet_core         diagnostics, spans, scoring, edits, stable public model
      |
vue_vet_reporters    deterministic text, JSON, SARIF, and GitHub rendering
```

`vue_vet_core`, `vue_vet_reactivity`, and `vue_vet_plugins` are prepared for
crates.io. Tagged releases publish them in dependency order via
`.github/workflows/release.yml` (`CARGO_REGISTRY_TOKEN`). The CLI / session /
Oxc boundary auto-loads default plugins. Per-crate roles:
[workspace crates](docs/crates.md). Also see
[vue_vet_reactivity](crates/vue_vet_reactivity/README.md),
[vue_vet_plugins](crates/vue_vet_plugins/README.md), and
[install docs](docs/install.md).


Vize is the semantic source of truth for Vue SFCs and templates. Oxc owns
JavaScript and TypeScript semantics. Vue Vet keeps one semantic analysis stack
instead of embedding a parallel structural-pattern engine.
Module tracing is worker-bounded, internal paths are exact workspace-relative
`FileId` / `ModuleId` values, and the long-lived session retains its source
snapshot, facts, structural graph partitions, module plans/graphs, diagnostics,
and reverse dependencies across LSP edits. The LSP uses a debounced latest-wins
worker; file/module failures produce scoped partial results without discarding
healthy cross-module links.

See [the architecture decision](docs/adr/0001-analysis-stack.md) and
[the roadmap](ROADMAP.md). Project resolution and Nuxt convention limitations
are documented in [the project graph guide](docs/project-graph.md).
Cache keys, baseline fingerprints, and diff completeness guarantees are
documented in [the cache and diff guide](docs/cache-baseline-diff.md).
The safe edit contract, current single-file application guarantees, and
conflict rules are documented in [the edit model guide](docs/edit-model.md).

Durable project rationale and agent guidance are indexed in the
[project context map](.agents/docs/README.md).

## Status

Alpha. The JSON contract is versioned and the reference fixture corpus is
covered by no-crash tests on Linux, macOS, and Windows. Vize itself is moving
quickly, so its dependency is pinned and upgrades must include fixture and
compatibility evidence.

See [CONTRIBUTING.md](CONTRIBUTING.md) for development workflow and
[SECURITY.md](SECURITY.md) for vulnerability reporting.

## Development

The repository pins Rust 1.98.0 and uses `just` as its task runner. Install
`just`, then prepare a fresh checkout with:

```sh
just setup
just roll-rust
```

`just setup` installs the pinned prek release, installs pre-commit and pre-push
hooks, and runs `just doctor` to verify the complete toolchain. Use
`just --list` to see focused formatting, linting, smoke-test, and fix tasks. CI
invokes the same recipes as local development.
