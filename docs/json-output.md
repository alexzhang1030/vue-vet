# JSON output contract

Vue Vet emits machine-readable results with `--format json`. The current wire
format is version 1:

```json
{
  "schema_version": 1,
  "tool": { "name": "vue-vet", "version": "0.1.0" },
  "ok": true,
  "mode": "full",
  "project": {
    "root": ".",
    "framework": "vue",
    "analyzed_files": ["src/App.vue"],
    "analyzed_file_count": 1,
    "files_scanned": 1,
    "complete": true,
    "skipped_checks": [],
    "skipped_check_reasons": {}
  },
  "diagnostics": [],
  "summary": {
    "score": 100,
    "finding_count": 0,
    "affected_file_count": 0,
    "by_severity": { "info": 0, "warning": 0, "error": 0 }
  },
  "evidence": {
    "status": "complete"
  },
  "reactivity": {
    "modules": 2,
    "bindings": 3,
    "scopes": 1,
    "edges": 2,
    "template_reads": 1,
    "hotspots": [
      {
        "id": "App.vue",
        "bindings": 2,
        "scopes": 1,
        "edges": 2,
        "template_reads": 1
      }
    ]
  },
  "error": null
}
```

`evidence.status` is the authoritative coverage contract for the facts behind
the report. It is `complete`, `partial`, or `unavailable`. Partial and
unavailable scans include `evidence.gaps`, with stable `code` values and
counts. `project.complete` remains available for compatibility; consumers
should read both fields when deciding whether an empty finding list is clean.

Cache lookup status and structured rejection reasons live on the session
snapshot and host telemetry. They stay outside the deterministic JSON result so
cold and warm scans retain byte-identical analysis output.

When the combined CLI baseline/diff scan retains an otherwise-filtered
finding in an unchanged file, JSON v1 includes an optional `diff_comparison`:
`base_commit` is the resolved Git commit and `finding_ids` is a sorted list of
IDs from this report's `diagnostics` array. Those findings were not reproduced
when only the changed tracked source bytes were restored from that commit.
The rest of the workspace and the scan configuration stay as they are in the
current scan; this is not a historical checkout or a
producer path/line attribution. Reports without retained comparison findings,
including ordinary changed-line findings and operational failures, omit this
object. It does not change finding IDs, scores, or baseline fingerprints.
When exactly one tracked source file was restored, the object adds its
repository-relative path as `single_restored_source`. This means restoring only
that file was enough for the listed findings not to reproduce in the comparison.
It does not establish a particular producer statement or exact causal line.
Joint comparisons omit this field rather than attribute findings to one file.

`reactivity` is an additive optional field (still `schema_version` 1). It summarizes the
static tracer so consumers can tell a clean score is not the same as “tracer did
nothing.” Totals cover traced modules, bindings, tracking scopes, dependency
edges, and template joins. `hotspots` lists up to five busiest modules. When
tracing fails, `error` is set on this object (and `project.skipped_checks`
includes `module_reactivity`). CLI `--format json` and MCP `vue_vet_scan` both
ship these totals. `--print-reactivity` also fills
`modules_detail` with per-module binding/scope/edge/template **string labels**
plus structured span details for editor consumers:

```json
{
  "id": "App.vue",
  "bindings": ["error:ref"],
  "scopes": [],
  "edges": ["template:if@11768 -> error"],
  "template_reads": ["error@if"],
  "binding_details": [
    {
      "name": "error",
      "kind": "ref",
      "span": { "offset": 420, "length": 5 },
      "label": "error  (ref)"
    }
  ],
  "edge_details": [
    {
      "from": "template:if@11768",
      "to": "error",
      "to_id": "error@420",
      "kind": "template",
      "span": { "offset": 11768, "length": 5 },
      "to_span": { "offset": 420, "length": 5 },
      "to_path": "error",
      "label": "v-if  →  error"
    },
    {
      "from": "label",
      "to": "props",
      "to_id": "props@420",
      "property": "count",
      "to_path": "props.count",
      "kind": "computed",
      "span": { "offset": 80, "length": 5 },
      "to_span": { "offset": 420, "length": 5 },
      "label": "label  →  props.count"
    }
  ],
  "scope_details": [
    {
      "kind": "computed",
      "callee": "computed",
      "binding": "derived",
      "span": { "offset": 80, "length": 40 },
      "label": "computed  →  derived",
      "uncertain_accesses": ["mystery"],
      "summary": "`derived` has no proven dependency; soft evidence maybe:mystery"
    }
  ],
  "template_details": [
    {
      "binding": "error",
      "surface": "if",
      "span": { "offset": 11768, "length": 5 },
      "label": "v-if  reads  error"
    }
  ],
  "binding_nav": {
    "inbound": {
      "error": [
        {
          "source": "edge",
          "from": "template:if@11768",
          "to_path": "error",
          "kind": "template",
          "span": { "offset": 11768, "length": 5 },
          "to_span": { "offset": 420, "length": 5 },
          "label": "v-if  →  error"
        }
      ]
    }
  }
}
```

`binding_nav` is an inspect index folded from `edge_details` + `template_details`.
Keys are inspect targets: bare `error`, bag `props`, or member `props.count`.
Bag-level inbound includes member edges and template joins on the bare name.
Member picks stay exact-`to_path` and inbound-only. TUI and the VS Code host
look this up when present and scan labels / `*_details` only as a fallback for
older JSON. The field is omitted when empty. Same facts as the edge list, not a
graph-version change.

`scope_details[].uncertain_accesses` lists soft under-approx evidence: identifier
roots of `.value` / `unref` / `toValue`, bare watch sources, or unclassified
static / computed member watch sources (`sources['active']`, `bag.current`) that were
analyzed but not classified as known bindings. The field is omitted when empty.
`scope_details[].unknown_calls` lists identifier/member callees the bounded
tracer did not follow. `follow_truncated` is true when helper follow hit the
depth cap or a recursive callee. Absence rules require complete coverage
(no unknown calls, no truncation, no uncertain accesses) before reporting
proven empty dependencies. `--explain-scope` JSON includes the same
`unknown_calls`, `follow_truncated`, `uncertain` (from `uncertain_accesses`),
and `analysis_complete` fields. `analysis_complete` is **false** when
`unknown_calls` is non-empty, `follow_truncated` is true, **or**
`uncertain` / `uncertain_accesses` is non-empty — omitted from JSON only
when true.
`scope_details[].summary` is the same one-line “would Vue re-run?” verdict as
`--explain-scope` / `ScopeExplain.summary` (omitted when unset).

`span` / `to_span` are source **byte** ranges (`offset` + `length`). Editors should
map them with UTF-8-aware `positionAt`. String label arrays remain for text
reports and older consumers; prefer `*_details` when present. Humanized `label`
fields match the reactivity TUI wording. When a dependency is a member read
(`props.count`), `property` and `to_path` are set; bare `to` stays the binding
name for rule matching.

JSON reports also include additive `component_nav` — a per-file `uses` /
`used_by` index of project-graph `component_usage` and `auto_component` edges
(template tag evidence spans). This is **structural component navigation**, not
parent `:prop` → child `defineProps` dataflow:

```json
{
  "modules": [
    {
      "id": "pages/index.vue",
      "uses": [
        {
          "peer": "components/Demo.vue",
          "kind": "auto_component",
          "specifier": "Demo",
          "span": { "offset": 40, "length": 4 }
        }
      ],
      "used_by": []
    }
  ]
}
```

Default `--format text` prints the same digest under a `Reactivity` footer after
the score line. The thin VS Code host under `editors/vscode/` consumes
`--format json --print-reactivity` and does not re-implement the tracer.

## Diagnostic identity

Each diagnostic includes an opaque `id` with a readable prefix:

```text
<normalized-file>::<line>:<column>::<rule-id>::<content-digest>
```

The identity is deterministic for an unchanged finding. It changes when its
normalized location, rule, severity, or user-visible message changes. Consumers
must compare it as an opaque string rather than parsing or constructing it.

Diagnostic `file` values and `project.analyzed_files` are relative to
`project.root` and use `/` separators on every operating system. `confidence` and `documentation`
come from Vue Vet-owned rule metadata. `documentation` is a repository-local
Markdown path so local tools and coding agents can read the exact rule guidance
without a network request.

An active diagnostic may include an optional `edits` array. Each edit has a
normalized repository-relative `file`, original-source byte `range`, exact
`replacement`, `applicability`, and originating `rule_id`. Absence of `edits`
means Vue Vet has no machine-authorized change for that finding; consumers must
not synthesize one from the diagnostic span. `--fix-dry-run` is the supported
way to validate and inspect the current safe plan without writing files.

Practice suggestions (`category: "practice"`) may also include an additive
`recommendation` object (still `schema_version` 1). They appear in
`diagnostics` and text `Suggestions` sections, but do **not** reduce
`summary.score` or fail the default CI exit. Set `practice = "off"` in
`vue-vet.toml` to drop the channel before reporting. Example:

```json
{
  "rule_id": "vue-vet/practice/vueuse-use-debounce-fn",
  "category": "practice",
  "severity": "info",
  "recommendation": {
    "kind": "ecosystem_api",
    "package": "@vueuse/core",
    "export": "useDebounceFn",
    "docs_url": "https://vueuse.org/core/useDebounceFn/",
    "import_example": "import { useDebounceFn } from '@vueuse/core'"
  }
}
```

LSP diagnostic `data` is a JSON object with opaque finding `id` and the same
optional `recommendation` when present. Finding `--explain` JSON nests
`recommendation` beside the rule docs payload.

## Assessment

Migration findings (`category: "migration"`) may include an additive
`assessment` object (still `schema_version` 1). They appear in `diagnostics`
and text `Assessment` sections, but do **not** reduce `summary.score` or fail
the default CI exit. The five IDs are off by default. Enable them with
`--group vapor-migration`, `assessment = "vapor"` in `vue-vet.toml`, or an
individual ID under `[rules]`. `--list-rules` still lists them.

`convertible` answers “can this component be converted to Vapor at all?”
(`yes` / `no` / `unknown`). `aggregate: "ready"` answers “is direct conversion
recommended right now?” and is produced only when `complete` is true, no check
is `blocked` / `unsupported` / `needs-verification`, and `runtime-envelope` is
`compiler-candidate`.

```json
{
  "rule_id": "vue-vet/migration/vapor-assessment",
  "category": "migration",
  "severity": "info",
  "assessment": {
    "kind": "vapor-migration",
    "opt_in": "script_vapor_attr",
    "complete": true,
    "unknown": [],
    "checks": [
      { "check": "toolchain-tuple", "verdict": "compiler-candidate", "reasons": ["match vue 3.6.0-rc.7 / plugin-vue 6.0.8"] },
      { "check": "sfc-compile-contract", "verdict": "compiler-candidate", "reasons": [] },
      { "check": "memo-contract-dropped", "verdict": "not-applicable", "reasons": [] },
      { "check": "interop-required", "verdict": "not-applicable", "reasons": [] },
      { "check": "ssr-hydration", "verdict": "not-applicable", "reasons": [] },
      { "check": "runtime-envelope", "verdict": "compiler-candidate", "reasons": [] }
    ],
    "aggregate": "ready",
    "convertible": "yes"
  }
}
```

LSP diagnostic `data` includes the same optional `assessment` when present.
Finding `--explain` JSON nests `assessment` beside the rule docs payload.

```json
{
  "file": "src/App.vue",
  "range": { "offset": 42, "length": 10 },
  "replacement": "",
  "applicability": "safe",
  "rule_id": "vue-vet/accessibility/no-autofocus"
}
```

## Completeness

An empty `diagnostics` array is clean only when `project.complete` is `true`.
Consumers must inspect `skipped_checks` and `skipped_check_reasons` when it is
false. `analyzed_files` is sorted and deduplicated so CI and agent consumers can
verify exact coverage instead of inferring it from a count.

`mode` is one of `full`, `baseline`, or `diff`. Filtering changes the reported
findings, not the analyzed-file coverage.

Recoverable analysis failures produce a partial result rather than an
operational failure. For example, an unfinished Vue file keeps `ok: true`, sets
`project.complete` to `false`, records the skipped project checks, and emits a
`vue-vet/analysis/parse-error` diagnostic for that file while continuing to
analyze the rest of the workspace. A partial result follows the normal finding
exit-code policy (typically exit code 1 when the parser diagnostic is active).

With `--format json`, operational failures also use version 1 and retain exit
code 2. They set `ok` and `project.complete` to `false`, leave diagnostics and
coverage empty when the scan never completed, set `summary.score` to `null`, and
provide the actionable failure in `error.message`. Text mode continues to write
operational failures to stderr. Invalid configuration, an unreadable root, and
other failures that prevent workspace analysis from starting remain operational
failures.

## `--list-rules` (composed registry inventory)

`--list-rules` prints the **live composed registry** (built-in + practice +
project + migration IDs), sorted by stable ID. It is an inventory, not a scan: project
`vue-vet.toml` preset, `practice`, `assessment`, and `[rules]` do not hide rows. Repeatable
`--group <slug>` may narrow the printed set to the union of those groups.
Unmapped rules omit `group` / `group_title`. Counts come from that same
in-memory registry — not from parsing source or Markdown.

JSON (`--format json`) is a versioned additive document (`kind` is
`rule_inventory`) so it cannot be mistaken for a scan report:

```json
{
  "schema_version": 1,
  "kind": "rule_inventory",
  "groups": [
    { "id": "tracking", "title": "Tracking" },
    { "id": "source-contracts", "title": "Source contracts" },
    { "id": "lifetime", "title": "Lifetime" },
    { "id": "derivation", "title": "Derivation" },
    { "id": "project", "title": "Project" },
    { "id": "vapor-migration", "title": "Vapor migration" }
  ],
  "counts": {
    "total": "<registry length>",
    "mapped": "<rows with a group>",
    "unmapped": "<rows without a group>",
    "by_group": { "tracking": "<n>", "project": "<n>" }
  },
  "rules": [
    {
      "id": "vue-vet/project/unresolved-import",
      "category": "project",
      "group": "project",
      "group_title": "Project",
      "severity": "error"
    }
  ]
}
```

`counts.*` are taken from the same in-memory registry as `rules` (not from
docs or source parsing). Do not hardcode a total in consumers.
Text mode prints dense columns `ID`, `CATEGORY`, `GROUP`, `SEVERITY`. Progress,
when enabled, stays on stderr so JSON stdout remains a single object.

`--list-rules` conflicts with protocol servers, `--print-config`, `--explain`,
`--explain-scope`, graph/TUI/fix/baseline/diff modes. `--group` is allowed on
scans and listing; it does not change `--lsp` / `--mcp` configuration.

Scan-time enabling is separate: `--group` writes `off` for non-selected known
IDs into the effective config used by analyze, cache identity, score, exit,
edits, and finding `--explain`. Default scans (no `--group`) are unchanged.
Finding `--explain` still nests `tracking` (`ScopeExplain`) when the diagnostic
sits on a tracking scope. Scan JSON does not add a selected-group summary field
by default.

## `--explain` (rule or finding documentation)

`--explain <RULE_OR_FINDING>` exits after printing documentation. Lookup and
scan orchestration live in `vue_vet_session` (shared with LSP/MCP);
the CLI only formats stdout. With `--format json` it prints a standalone
object — not wrapped in `schema_version` / `diagnostics`.

### Rule id

A full rule id (for example `vue-vet/security/no-v-html`) is an early-exit lookup
with no scan:

```json
{
  "rule_id": "vue-vet/security/no-v-html",
  "category": "security",
  "severity": "warning",
  "confidence": "high",
  "documentation": "docs/rules/security/no-v-html.md",
  "body": "# `vue-vet/security/no-v-html`\n…",
  "body_path": "/path/to/docs/rules/security/no-v-html.md"
}
```

`documentation` matches the path shape on scan diagnostics. When the Markdown
file cannot be found (for example a binary-only install without the docs tree),
`body` is omitted and `body_error` explains why. Unknown rule ids use the normal
operational-failure contract (exit 2). Text mode prints the same fields as a
short header plus the Markdown body.

### Finding id

An opaque diagnostic id from a prior JSON report (values containing `::`) triggers
a scan of the CLI path, exact id match, then evidence plus nested rule docs:

```json
{
  "id": "basic.vue::2:9::vue-vet/security/no-v-html::…",
  "file": "basic.vue",
  "span": { "offset": 19, "length": 6, "line": 2, "column": 9 },
  "severity": "warning",
  "confidence": "high",
  "message": "`v-html` can render untrusted HTML into the page",
  "help": "Prefer normal template interpolation. …",
  "rule": {
    "rule_id": "vue-vet/security/no-v-html",
    "category": "security",
    "severity": "warning",
    "confidence": "high",
    "documentation": "docs/rules/security/no-v-html.md",
    "body": "# `vue-vet/security/no-v-html`\n…"
  }
}
```

Re-run with the same scan path that produced the id. A missing match is an
operational failure (exit 2). Consumers still treat `id` as opaque; the CLI only
matches the full string.

When the finding’s span sits inside a tracking scope (computed, `watchEffect`,
…), JSON may include optional `tracking` — the same payload as
[`--explain-scope`](#explain-scope-tracking-scope) for that scope. Text mode
appends the scope section after rule docs.

## `--explain-scope` (tracking scope)

`--explain-scope <QUERY>` scans the CLI path and answers **would Vue re-run this
scope when state changes?** from static tracer facts (not DevTools). With
`--format json` it prints a standalone `ScopeExplain` object (or an array when
multiple scopes match) — not wrapped in `schema_version` / `diagnostics`. The
MCP tool `vue_vet_explain_scope` returns the same JSON (`query` plus optional
scan `path`). The stdio MCP server reuses the `ProjectSession` from a prior
scan of that path instead of opening a new one. `vue-vet --lsp` hover uses
`file:@offset` and renders the same payload as Markdown. The thin VS Code
Explain Scope command uses that same query against the workspace path and
keeps the disk cache.

### Query forms

| Query | Matches |
| --- | --- |
| `label` | Scope binding `label` (or callee name) |
| `App.vue:label` | Binding in modules whose id ends with `App.vue` (other graphs skipped) |
| `App.vue:` / `App.vue` | All scopes in matching modules (path-like / extension) |
| `@42` | Scope whose span **starts** at byte 42; if none, the tightest scope **covering** that byte (same rule as finding `--explain`) |
| `App.vue:@42` | Same start-then-covering rule, only in modules whose id ends with `App.vue` (LSP hover and the thin VS Code command) |
| `computed@42` | Callee (or binding / module) + span **start** (exact; no covering fallback) |

Unknown queries are operational failures (exit 2).

### Compare one named scope between checkouts

```sh
vue-vet ./head --scope-before ./base \
  --explain-scope 'src/CapacityDemo.vue:statusLabel' --format text
```

Both paths are analyzed independently by the same Vue Vet executable. The
query must resolve to one named scope with the same relative module ID,
binding, kind, and callee in each checkout. Missing or ambiguous matches
are operational failures (exit 2), not inferred scope additions/deletions.
Use the same analysis settings and install the necessary dependencies in
both checkouts. The default scope explain command and its JSON are unchanged.

With `--format json`, this comparison has `schema_version: 2` and a named
scope identity, full `before` / `after` scope evidence, and sorted `changes`.
Each change contains a binding/property and before/after read evidence,
with each span relative to its own checkout. It reports added or removed
**static tracking evidence**, or changes in the read kind or its modeled
reactive guard inputs/roles. When the side without tracking evidence has
analysis gaps or unpaired paths the change is `unknown`, not read absence.
Location-only edits and repeated identical evidence do not count as changes.
Generated offset identities are not matched (`unpaired_offset_paths`).
Schema 2 additionally compares modeled branch predicates for a single
matching tracked read on each side. A changed row may carry optional
`before_condition` and `after_condition` strings, such as `gate.value is false`
for an alternate arm. The existing guard and read spans are retained.
The subset is static reactive reads (including supported
local const snapshots), logical negation, ordered conjunctions, and
strict equality or relational comparisons against supported literals.
Only the expression shape is compared, ignoring whitespace, grouping
parentheses, and offsets; this is not a JavaScript equivalence check.

A null `predicate` means the test exists but the tracer cannot model it.
`uncompared_predicates` lists read paths with the same kind and guard inputs, but unsupported or
ambiguous branch conditions; these are not reported as changes just
because their text differs. Early-exit, short-circuit, and switch guards
keep their existing input/role evidence. This does not pair renames or
promise runtime subscriptions or scheduling behavior. Consumers requiring
the original version-1 semantics should check `schema_version`; existing
fields and change labels are retained.

For a returned zero-argument call in an inline synchronous computed arrow
getter, scope comparison can also follow a named relative import to the same
directly exported synchronous function on both sides. If the helper's
comparable evidence changes (or its predicate is unknown), optional
`imported_helper` contains `caller_module_id` for the before/after `*_call`
spans and `definition_module_id` for `*_definition`, read, and guard spans.
Each span is still relative to its respective checkout. Compare the same
exported name and module, not only a local alias. Re-exports, mutable
definitions, proxy or opaque calls, conditional callers, and installed
packages are not followed. No helper result does not prove read absence:
the ordinary caller's unknown-call evidence is retained. The text label
“bounded comparison via direct import” refers only to this extra evidence,
not to completeness of the ordinary caller graph.

A direct helper can also take one stable named argument. This requires the
same top-level caller `const` binding on both sides, initialized by a direct
Vue `reactive` import over a small primitive record and used only as the
helper argument. The function must take one plain parameter and read only
known static fields of it. Spreads, defaults, destructuring, unknown or
opaque types, object accessors, mutation, and escaping aliases are not
followed. For Vue SFCs, the committed facts must also show one script and
no binding escape through a plain inline template. A template rendering only
the computed result is supported. If a warm cache has no file facts, the
comparison rebuilds them only from its immutable source snapshot. Missing
or incomplete proof, unusually large non-script blocks, external templates, a second script, and opaque
template expressions are not followed. Renaming
only the helper parameter does not change evidence;
normalized paths use the caller binding (for example, `stats.samples`).
Optional `imported_helper.argument` records that binding and each checkout's
caller declaration/use and definition parameter/name. Parameter spans are
relative to `definition_module_id`; caller declaration/use spans are relative
to `caller_module_id`. The ordinary caller still reports its analysis gaps.

### JSON shape

```json
{
  "module_id": "placeholder.vue",
  "kind": "computed",
  "callee": "computed",
  "binding": "label",
  "span": { "offset": 48, "length": 24, "line": 3, "column": 15 },
  "summary": "`label` has no known reactive dependency in the analyzed scope",
  "tracks": [],
  "does_not_track": [],
  "uncertain": []
}
```

- `tracks` — dependency paths that participate in tracking (`unconditional` /
  `conditional`), each with `path`, `reason`, `reason_label`, `span`, optional
  `guards` (display paths), and optional `guard_evidence` (reactive guard
  reads with `binding`, optional `property`, `role`, and `span`). For a direct local constant snapshot, the span is the
  original access that feeds the guard, not the alias use. A plain
  condition may make a read conditional without adding any reactive guard.
  `unconditional` means no modeled control-flow guard, not a claim about
  unmodeled execution or getter run counts.
- `does_not_track` — reads that do **not** establish tracking (`after_await`,
  `outside_tracking`).
- `uncertain` — soft `maybe:` roots that were not classified as known bindings.
- `evaluation_gaps` — optional source-located sites that can execute
  unmodeled code during tracking: `constructor`, `tagged_template`,
  `spread`, or `iterator`. Each has a `kind` and `span`. A gap neither
  invents a dependency nor lets absence rules conclude there is none.
- `summary` — one-line human/agent verdict. `analysis_complete` signals no
  known gaps in the bounded tracer, not whole-program reachability.

Text mode prints the same fields as a short header (`tracking scope`, module,
kind, summary, tracks / does not track lists).

## Agent consumption

The JSON report is the complete fact layer, not a generated fix prompt. Agents
should group diagnostics by `rule_id`, prioritize severity and confidence, read
the referenced source and local documentation (`--explain` / MCP `vue_vet_explain`
or the `documentation` path), and ask `--explain-scope` / MCP
`vue_vet_explain_scope` when the question is “would Vue re-run this scope?”.
Verify a finding before editing. An edit is actionable only when Vue
Vet emits it with explicit applicability; a diagnostic without one remains
manual. Future bounded handoff prompts may point to this report, but must not
replace it or silently omit lower-priority findings.

## Compatibility

- `schema_version` is required; consumers must branch on versions they support.
- Version 1 is the initial public report contract and includes explicit tool,
  mode, coverage, identity, metadata, summary, and error fields.
- Before the first alpha release, version 1 may change without compatibility
  guarantees. After alpha, incompatible changes require a new schema version.
- Adding optional fields is backward-compatible within version 1.
- Removing fields, changing their meaning or type, or changing diagnostic
  identity semantics requires a new schema version.
- Object field order is not significant. Array order is deterministic.

Configuration, graph debug output, cache files, and baselines remain
independently versioned formats.

## Patch-level tracking verification

This experimental verifier is available only in a source build with the
`patch-verifier` Cargo feature. The default npm package and release binary
do not include the flag. For a prebuilt Linux x64 CI artifact, see
[Run the patch verifier without Cargo](patch-verifier-ci.md). To build from
source, pin the tool checkout to a reviewed commit and use
the Rust toolchain specified by that checkout:

```sh
cargo run --locked --manifest-path "$VUE_VET_SOURCE/Cargo.toml" \
  -p vue-vet --features patch-verifier -- ./head --verify-reactivity-before ./base
```

The initial build compiles the tool; cache Cargo's build directory in
automation if appropriate. The command emits JSON and needs no scope query. It compares
changed Vue/JS/TS sources and their direct importing dependents, using the
ordinary tracer's facts and the scoped comparison model. It is not a second
analyzer or a runtime test. Both checkouts must be directories. The verifier
reads their live filesystem contents, including untracked source files;
staging identical files does not change the result. It does not use the Git
index or ordinary `--diff` mode. Unrelated unchanged scopes are not evaluated.

- Exit **0** / `unchanged_within_model`: at least one affected scope was
  compared, all selected proof was conclusive, and no comparable tracking
  evidence changed. This asserts only the supported model, not runtime
  equivalence, favorable scheduling, or absence of unrelated lint problems.
- Exit **1** / `changed`: there is a proved static tracking-evidence change.
  Inspect `scopes[].changes` for binding/property, reasons, before/after
  reads, guard spans and normalized predicates. `before_source` and
  `after_source` identify the actual file of those spans; an extracted
  helper may reside in a different file from the matched caller.
- Exit **2** / `unknown`: no proved change, but some required evidence is
  missing or ambiguous, no scope could be compared, or an analysis limit
  was reached. Missing counterparts, unsupported helpers/predicates,
  changed skipped sources, unresolved effects of a direct import, and a
  known dependency frontier beyond one hop are not successful proof.

The top-level `schema_version` is **1**. `model_complete` is false if
any part is inconclusive, even when other proved changes produce exit 1.
`problems` records file/workspace reasons; `scopes` records per-scope
results in deterministic graph order (base candidates followed by head-only candidates). The
inventory covers recognized source extensions, resolver/manifest inputs
and visible excluded sources, skipping `.git` and `node_modules`. Limits
are 64 affected files, 128 scope identities, 512 modeled reads per scope,
256 direct links, 256 problems, 4,096 inventoried inputs and 32 MiB of input bytes (with a cap of 16,384
visited entries). `truncated` means the retained model is not a complete
verification. Ordinary scans and `--scope-before` retain their contracts.
