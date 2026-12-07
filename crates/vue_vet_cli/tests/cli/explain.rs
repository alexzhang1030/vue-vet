use super::helpers::*;

#[test]
fn explain_prints_builtin_rule_metadata_and_documentation() {
  let output = run_from_workspace(&["--explain", "vue-vet/security/no-v-html"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "explain known rules must succeed: {stdout}");
  assert!(stdout.contains("vue-vet/security/no-v-html"));
  assert!(stdout.contains("category: security"));
  assert!(stdout.contains("documentation: docs/rules/security/no-v-html.md"));
  assert!(stdout.contains("v-html"), "body must include rule markdown: {stdout}");
}

#[test]
#[expect(clippy::panic, reason = "malformed explain JSON must fail the integration test")]
fn explain_json_is_structured_and_early_exit() {
  let output = run_from_workspace(&["--explain", "vue-vet/security/no-v-html", "--format", "json"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "json explain must succeed: {stdout}");
  let Ok(parsed) = serde_json::from_str::<Value>(&stdout) else {
    panic!("explain JSON must parse: {stdout}");
  };
  assert_eq!(parsed.get("rule_id").and_then(Value::as_str), Some("vue-vet/security/no-v-html"));
  assert_eq!(
    parsed.get("documentation").and_then(Value::as_str),
    Some("docs/rules/security/no-v-html.md")
  );
  assert!(parsed.get("body").and_then(Value::as_str).is_some_and(|body| body.contains("v-html")));
  assert!(parsed.get("diagnostics").is_none(), "explain must not emit a scan report");
}

#[test]
fn explain_supports_project_rules() {
  let output = run_from_workspace(&["--explain", "vue-vet/project/unresolved-import"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "project rule explain must succeed: {stdout}");
  assert!(stdout.contains("documentation: docs/project-graph.md"));
  assert!(stdout.contains("Project graph") || stdout.contains("project graph"));
}

#[test]
fn lsp_flag_is_advertised_in_help() {
  let output = run(&["--help"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "help must succeed: {stdout}");
  assert!(stdout.contains("--lsp"), "help must advertise the language server flag: {stdout}");
  assert!(stdout.contains("--mcp"), "help must advertise the MCP server flag: {stdout}");
  assert!(stdout.contains("--list-rules"), "help must advertise rule inventory: {stdout}");
  assert!(stdout.contains("--group"), "help must advertise group selection: {stdout}");
}

#[test]
fn explain_rejects_unknown_rule_ids() {
  let output = run_from_workspace(&["--explain", "vue-vet/missing/rule"]);
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert_eq!(output.status.code(), Some(2), "unknown explain targets are operational failures");
  assert!(
    stderr.contains("unknown rule") && stderr.contains("vue-vet/missing/rule"),
    "stderr must name the unknown id: {stderr}"
  );
}

#[test]
#[expect(clippy::panic, reason = "malformed scan/explain JSON must fail the integration test")]
fn explain_finding_includes_evidence_and_rule_docs() {
  let path = fixture("rules/no-v-html/invalid/basic.vue");
  let path_argument = path.to_string_lossy();
  let scan = run(&[path_argument.as_ref(), "--format", "json"]);
  let scan_stdout = String::from_utf8_lossy(&scan.stdout);
  assert!(scan.status.success(), "fixture scan must succeed: {scan_stdout}");
  let Ok(scan_json) = serde_json::from_str::<Value>(&scan_stdout) else {
    panic!("scan JSON must parse: {scan_stdout}");
  };
  let Some(finding_id) =
    scan_json.pointer("/diagnostics/0/id").and_then(Value::as_str).map(str::to_owned)
  else {
    panic!("fixture must emit a diagnostic id: {scan_stdout}");
  };

  let explained = run(&[path_argument.as_ref(), "--explain", &finding_id, "--format", "json"]);
  let stdout = String::from_utf8_lossy(&explained.stdout);
  assert!(explained.status.success(), "finding explain must succeed: {stdout}");
  let Ok(parsed) = serde_json::from_str::<Value>(&stdout) else {
    panic!("explain JSON must parse: {stdout}");
  };
  assert_eq!(parsed.get("id").and_then(Value::as_str), Some(finding_id.as_str()));
  assert!(
    parsed.get("message").and_then(Value::as_str).is_some_and(|message| message.contains("v-html")),
    "finding evidence must include the diagnostic message: {stdout}"
  );
  assert_eq!(
    parsed.pointer("/rule/rule_id").and_then(Value::as_str),
    Some("vue-vet/security/no-v-html")
  );
  assert!(
    parsed
      .pointer("/rule/body")
      .and_then(Value::as_str)
      .is_some_and(|body| body.contains("v-html")),
    "finding explain must nest rule markdown: {stdout}"
  );
  assert!(parsed.get("diagnostics").is_none(), "finding explain must not emit a scan report");

  let text = run(&[path_argument.as_ref(), "--explain", &finding_id]);
  let text_stdout = String::from_utf8_lossy(&text.stdout);
  assert!(text.status.success(), "text finding explain must succeed: {text_stdout}");
  assert!(text_stdout.contains("finding: "));
  assert!(text_stdout.contains("message: "));
  assert!(text_stdout.contains("vue-vet/security/no-v-html"));
}

#[test]
fn explain_rejects_unknown_finding_ids() {
  let path = fixture("rules/no-v-html/invalid/basic.vue");
  let output = run(&[
    path.to_string_lossy().as_ref(),
    "--explain",
    "basic.vue::1:1::vue-vet/security/no-v-html::0000000000000000000000000000000000000000000000000000000000000000",
  ]);
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert_eq!(output.status.code(), Some(2), "unknown finding ids are operational failures");
  assert!(
    stderr.contains("no finding with id"),
    "stderr must say the finding was missing: {stderr}"
  );
}

#[test]
#[expect(clippy::panic, reason = "malformed explain-scope JSON must fail the integration test")]
fn explain_scope_answers_would_vue_rerun() {
  let path = fixture("rules/no-computed-without-dependency/invalid/placeholder.vue");
  let path_argument = path.to_string_lossy();
  let output = run(&[path_argument.as_ref(), "--explain-scope", "label", "--format", "json"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "explain-scope must succeed: {stdout}");
  let Ok(parsed) = serde_json::from_str::<Value>(&stdout) else {
    panic!("explain-scope JSON must parse: {stdout}");
  };
  assert_eq!(parsed.get("kind").and_then(Value::as_str), Some("computed"));
  assert_eq!(parsed.get("binding").and_then(Value::as_str), Some("label"));
  assert!(
    parsed
      .get("summary")
      .and_then(Value::as_str)
      .is_some_and(|summary| summary.contains("no known reactive dependency")),
    "scope explain must describe the absence of known dependencies: {stdout}"
  );
  assert!(parsed.get("diagnostics").is_none(), "explain-scope must not emit a scan report");

  let text = run(&[path_argument.as_ref(), "--explain-scope", "label"]);
  let text_stdout = String::from_utf8_lossy(&text.stdout);
  assert!(text.status.success(), "text explain-scope must succeed: {text_stdout}");
  assert!(text_stdout.contains("tracking scope"));
  assert!(text_stdout.contains("summary:"));
  assert!(text_stdout.contains("no known reactive dependency"));
}

#[test]
#[expect(clippy::panic, reason = "malformed explain-scope JSON must fail the integration test")]
fn explain_scope_at_offset_covers_mid_span() {
  let path = fixture("rules/no-computed-without-dependency/invalid/placeholder.vue");
  let path_argument = path.to_string_lossy();
  let by_name = run(&[path_argument.as_ref(), "--explain-scope", "label", "--format", "json"]);
  let by_name_stdout = String::from_utf8_lossy(&by_name.stdout);
  assert!(by_name.status.success(), "binding query must succeed: {by_name_stdout}");
  let Ok(named) = serde_json::from_str::<Value>(&by_name_stdout) else {
    panic!("explain-scope JSON must parse: {by_name_stdout}");
  };
  let Some(offset) = named.pointer("/span/offset").and_then(Value::as_u64) else {
    panic!("named explain must include span.offset: {by_name_stdout}");
  };
  let Some(length) = named.pointer("/span/length").and_then(Value::as_u64) else {
    panic!("named explain must include span.length: {by_name_stdout}");
  };
  let mid = offset.saturating_add(length / 2).max(offset.saturating_add(1));
  let output =
    run(&[path_argument.as_ref(), "--explain-scope", &format!("@{mid}"), "--format", "json"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "mid-span @offset must resolve: {stdout}");
  let Ok(parsed) = serde_json::from_str::<Value>(&stdout) else {
    panic!("explain-scope JSON must parse: {stdout}");
  };
  assert_eq!(parsed.get("binding").and_then(Value::as_str), Some("label"));

  let printed =
    run(&[path_argument.as_ref(), "--format", "json", "--print-reactivity", "--no-cache"]);
  let printed_stdout = String::from_utf8_lossy(&printed.stdout);
  let Ok(report) = serde_json::from_str::<Value>(&printed_stdout) else {
    panic!("print-reactivity JSON must parse: {printed_stdout}");
  };
  let Some(summary) =
    report.pointer("/reactivity/modules_detail/0/scope_details/0/summary").and_then(Value::as_str)
  else {
    panic!("scope_details must carry summary: {printed_stdout}");
  };
  assert!(
    summary.contains("no known reactive dependency"),
    "digest summary must match explain-scope: {summary}"
  );
}

#[test]
fn explain_scope_rejects_unknown_queries() {
  let path = fixture("rules/no-computed-without-dependency/invalid/placeholder.vue");
  let output = run(&[path.to_string_lossy().as_ref(), "--explain-scope", "missingBinding"]);
  let stderr = String::from_utf8_lossy(&output.stderr);
  assert_eq!(output.status.code(), Some(2), "unknown scope queries are operational failures");
  assert!(
    stderr.contains("no tracking scope matched"),
    "stderr must say no scope matched: {stderr}"
  );
}

#[test]
#[expect(clippy::panic, reason = "malformed explain-scope JSON must fail the integration test")]
fn explain_scope_distinguishes_hoisted_and_guarded_heatmap_reads() {
  let source = concat!(
    "<script setup lang=\"ts\">\r\n",
    "import { computed, reactive } from 'vue';\r\n",
    "const stats = reactive({ samples: 119, frameP95: 20 });\r\n",
    "const eager = computed(() => {\r\n",
    "  const frame = stats.frameP95;\r\n",
    "  if (stats.samples < 120) return '采样中';\r\n",
    "  return frame > 24 ? 'over budget' : 'smooth';\r\n",
    "});\r\n",
    "const guarded = computed(() => {\r\n",
    "  const samples = stats.samples;\r\n",
    "  if (samples < 120) return '采样中';\r\n",
    "  return stats.frameP95 > 24 ? 'over budget' : 'smooth';\r\n",
    "});\r\n</script>\r\n<template>{{ eager }} / {{ guarded }}</template>\r\n",
  );
  let project = TempProject::new("scope-branch-proof", source);
  let path = project.source_path();
  for (binding, reason, read_offset) in [
    ("eager", "unconditional", source.find("stats.frameP95")),
    ("guarded", "conditional", source.rfind("stats.frameP95")),
  ] {
    let output = run(&[
      path.to_string_lossy().as_ref(),
      "--no-cache",
      "--explain-scope",
      binding,
      "--format",
      "json",
    ]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{binding}: {stdout}");
    let Ok(parsed) = serde_json::from_str::<Value>(&stdout) else {
      panic!("invalid JSON: {stdout}");
    };
    let Some(metric) = parsed.get("tracks").and_then(Value::as_array).and_then(|tracks| {
      tracks.iter().find(|item| item.get("path").and_then(Value::as_str) == Some("stats.frameP95"))
    }) else {
      panic!("frameP95 not traced: {stdout}");
    };
    assert_eq!(metric.get("reason").and_then(Value::as_str), Some(reason), "{stdout}");
    assert_eq!(
      metric.pointer("/span/offset").and_then(Value::as_u64),
      read_offset.map(|offset| offset as u64)
    );
    if binding == "guarded" {
      assert_eq!(
        metric.pointer("/guard_evidence/0/role").and_then(Value::as_str),
        Some("early_exit")
      );
      assert_eq!(
        metric.pointer("/guard_evidence/0/property").and_then(Value::as_str),
        Some("samples")
      );
      assert_eq!(
        metric.pointer("/guard_evidence/0/span/offset").and_then(Value::as_u64),
        source.rfind("stats.samples").map(|offset| offset as u64)
      );
    } else {
      assert!(metric.get("guard_evidence").is_none(), "{stdout}");
    }
  }
}

#[test]
#[expect(clippy::panic, reason = "invalid CLI output must fail the integration test")]
fn opaque_constructor_does_not_prove_dependency_absence() {
  let source = concat!(
    "<script setup>\r\n",
    "import { computed, ref } from 'vue';\r\n",
    "const state = ref(1);\r\n",
    "class Snapshot { constructor() { this.value = state.value; } }\r\n",
    "const opaque = computed(() => { const note = '🌱'; return new Snapshot(); });\r\n",
    "const plain = computed(() => 1);\r\n",
    "</script>\r\n<template>{{ opaque }} {{ plain }}</template>\r\n",
  );
  let project = TempProject::new("opaque-constructor", source);
  let path = project.source_path();
  let args = path.to_string_lossy();
  let output = run(&[args.as_ref(), "--no-cache", "--explain-scope", "opaque", "--format", "json"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "{stdout}");
  let Ok(json) = serde_json::from_str::<Value>(&stdout) else { panic!("{stdout}") };
  assert_eq!(json.get("analysis_complete").and_then(Value::as_bool), Some(false));
  assert!(json.get("tracks").is_none(), "do not invent a concrete dependency: {stdout}");
  assert_eq!(json.pointer("/evaluation_gaps/0/kind").and_then(Value::as_str), Some("constructor"));
  assert_eq!(
    json.pointer("/evaluation_gaps/0/span/offset").and_then(Value::as_u64),
    source.find("new Snapshot()").map(|offset| offset as u64)
  );
  let output = run(&[args.as_ref(), "--no-cache", "--explain-scope", "opaque"]);
  assert!(String::from_utf8_lossy(&output.stdout).contains("constructor at 5:"));
  let output = run(&[args.as_ref(), "--no-cache", "--format", "json"]);
  let stdout = String::from_utf8_lossy(&output.stdout);
  let Ok(json) = serde_json::from_str::<Value>(&stdout) else { panic!("{stdout}") };
  let Some(diags) = json.get("diagnostics").and_then(Value::as_array) else { panic!("{stdout}") };
  let absence: Vec<_> = diags
    .iter()
    .filter(|diag| {
      diag.get("rule_id").and_then(Value::as_str)
        == Some("vue-vet/reactivity/no-computed-without-dependency")
    })
    .collect();
  assert_eq!(absence.len(), 1, "only the pure control may report absence: {stdout}");
  assert_eq!(
    absence.first().and_then(|diag| diag.pointer("/span/line")).and_then(Value::as_u64),
    Some(6),
    "{stdout}"
  );
}

const SCOPE_DIFF_BASE: &str = r"<script setup>
import { computed, ref } from 'vue'
const gate = ref(false)
const metric = ref(1)
const removed = ref(2)
const label = computed(() => {
  const m = metric.value
  if (gate.value) return m
  return m + removed.value
})
</script>";

#[expect(clippy::panic, reason = "test explain-scope comparison output")]
fn scope_diff_json(before: &TempProject, after: &TempProject) -> Value {
  let output = run(&[
    &after.root().to_string_lossy(),
    "--scope-before",
    &before.root().to_string_lossy(),
    "--explain-scope",
    "App.vue:label",
    "--no-cache",
    "--format",
    "json",
  ]);
  assert!(
    output.status.success(),
    "stdout: {}\nstderr: {}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  let Ok(value) = serde_json::from_slice(&output.stdout) else {
    panic!("invalid scope diff: {}", String::from_utf8_lossy(&output.stdout));
  };
  value
}

#[test]
fn scope_before_compares_two_checkouts_and_preserves_source_evidence() {
  let before = TempProject::new("scope-before", SCOPE_DIFF_BASE);
  let changed = r"<script setup>
import { computed, ref } from 'vue'
const gate = ref(false)
const metric = ref(1)
const added = ref(3)
const label = computed(() => {
  if (gate.value) return metric.value
  return added.value
})
</script>";
  let after = TempProject::new("scope-after", changed);
  let diff = scope_diff_json(&before, &after);
  assert_eq!(diff.get("schema_version").and_then(Value::as_u64), Some(2));
  assert_eq!(diff.get("module_id").and_then(Value::as_str), Some("App.vue"));
  assert_eq!(diff.get("binding").and_then(Value::as_str), Some("label"));
  let text = |path| diff.pointer(path).and_then(Value::as_str);
  let offset = |path| diff.pointer(path).and_then(Value::as_u64);
  assert_eq!(text("/changes/0/binding"), Some("added"));
  assert_eq!(text("/changes/0/change"), Some("tracking_evidence_added"));
  assert_eq!(text("/changes/1/binding"), Some("metric"));
  assert_eq!(text("/changes/1/change"), Some("evidence_changed"));
  assert_eq!(text("/changes/1/before/0/reason"), Some("unconditional"));
  assert_eq!(
    offset("/changes/1/before/0/span/offset"),
    SCOPE_DIFF_BASE.find("metric.value").map(|offset| offset as u64)
  );
  assert_eq!(text("/changes/1/after/0/reason"), Some("conditional"));
  assert_eq!(
    offset("/changes/1/after/0/span/offset"),
    changed.find("metric.value").map(|offset| offset as u64)
  );
  assert_eq!(
    offset("/changes/1/after/0/guard_evidence/0/span/offset"),
    changed.find("gate.value").map(|offset| offset as u64)
  );
  assert_eq!(text("/changes/2/binding"), Some("removed"));
  assert_eq!(text("/changes/2/change"), Some("tracking_evidence_removed"));
}

#[test]
fn scope_before_keeps_unknown_separate_and_ignores_offset_only_changes() {
  let before = TempProject::new("scope-before-known", SCOPE_DIFF_BASE);
  let moved = TempProject::new(
    "scope-after-moved",
    &format!("<!-- 测试 -->\r\n{}", SCOPE_DIFF_BASE.replace('\n', "\r\n")),
  );
  let diff = scope_diff_json(&before, &moved);
  assert_eq!(diff.get("changes"), Some(&serde_json::json!([])));
  assert_ne!(diff.pointer("/before/span/offset"), diff.pointer("/after/span/offset"));

  let unknown = r#"<script setup lang="ts">
import { computed, ref } from 'vue'
const metric = ref(1)
declare const Box: new () => unknown
const label = computed(() => {
  new Box()
  return metric.value
})
</script>"#;
  let after = TempProject::new("scope-after-unknown", unknown);
  let diff = scope_diff_json(&before, &after);
  assert_eq!(diff.pointer("/after/analysis_complete").and_then(Value::as_bool), Some(false));
  assert_eq!(diff.pointer("/changes/1/binding").and_then(Value::as_str), Some("removed"));
  assert_eq!(diff.pointer("/changes/1/change").and_then(Value::as_str), Some("unknown"));
  assert_eq!(diff.pointer("/changes/1/after"), Some(&serde_json::json!([])));
}

#[test]
fn scope_before_refuses_to_pair_ambiguous_matches() {
  let before = TempProject::new("scope-before-ambiguous", SCOPE_DIFF_BASE);
  let _other = before.write_source("other/App.vue", SCOPE_DIFF_BASE);
  let after = TempProject::new("scope-after-ambiguous", SCOPE_DIFF_BASE);
  let output = run(&[
    &after.root().to_string_lossy(),
    "--scope-before",
    &before.root().to_string_lossy(),
    "--explain-scope",
    "App.vue:label",
    "--no-cache",
  ]);
  assert_eq!(output.status.code(), Some(2));
  assert!(String::from_utf8_lossy(&output.stderr).contains("one matching scope"));
}

#[test]
fn scope_before_detects_escaping_throw_but_not_a_caught_throw_guard() {
  let recovered = r"<script setup>
import { computed, ref } from 'vue'
const gate = ref(false)
const metric = ref(1)
const label = computed(() => {
  try { if (gate.value) throw 0 } catch {}
  return metric.value
})
</script>";
  let before = TempProject::new("scope-catching", recovered);
  let thrown = recovered.replace("catch {}", "catch { throw 1 }");
  let after = TempProject::new("scope-rethrowing", &thrown);
  let diff = scope_diff_json(&before, &after);
  let val = |path| diff.pointer(path).and_then(Value::as_str);
  let offset = |path| diff.pointer(path).and_then(Value::as_u64);
  assert_eq!(val("/changes/0/binding"), Some("metric"));
  assert_eq!(val("/changes/0/change"), Some("evidence_changed"));
  assert_eq!(val("/changes/0/before/0/reason"), Some("unconditional"));
  assert_eq!(val("/changes/0/after/0/reason"), Some("conditional"));
  assert!(diff.pointer("/changes/0/before/0/guard_evidence").is_none());
  assert_eq!(val("/changes/0/after/0/guard_evidence/0/role"), Some("early_exit"));
  assert_eq!(
    offset("/changes/0/after/0/guard_evidence/0/span/offset"),
    thrown.find("gate.value").map(|offset| offset as u64)
  );
}

#[test]
fn scope_before_compares_branch_arms_and_keeps_input_spans() {
  let source = "<script setup>\n\
    import { computed, ref } from 'vue'\n\
    const gate = ref(false)\n\
    const metric = ref(1)\n\
    const label = computed(() => gate.value ? metric.value : 0)\n\
    </script>";
  let alternate = source.replace("metric.value : 0", "0 : metric.value");
  let before = TempProject::new("scope-before-consequent", source);
  let after = TempProject::new("scope-after-alternate", &alternate);
  let diff = scope_diff_json(&before, &after);
  let metric = "/changes/0";
  assert_eq!(diff.pointer(&format!("{metric}/binding")).and_then(Value::as_str), Some("metric"));
  assert_eq!(
    diff.pointer(&format!("{metric}/change")).and_then(Value::as_str),
    Some("evidence_changed")
  );
  for (side, expected) in [("before", true), ("after", false)] {
    let guard = format!("{metric}/{side}/0/guard_evidence/0");
    let expected_condition = if expected { "gate.value is true" } else { "gate.value is false" };
    assert_eq!(
      diff.pointer(&format!("{metric}/{side}_condition")).and_then(Value::as_str),
      Some(expected_condition)
    );
    assert_eq!(
      diff.pointer(&format!("{guard}/span/offset")).and_then(Value::as_u64),
      source.find("gate.value").map(|offset| offset as u64)
    );
  }
  let output = run(&[
    &after.root().to_string_lossy(),
    "--scope-before",
    &before.root().to_string_lossy(),
    "--explain-scope",
    "App.vue:label",
    "--no-cache",
  ]);
  let display = String::from_utf8_lossy(&output.stdout);
  assert!(output.status.success(), "{display}");
  assert!(display.contains("branch gate.value is true"), "{display}");
  assert!(display.contains("branch gate.value is false"), "{display}");
  for _ in 0..2 {
    let output = run(&[
      &after.root().to_string_lossy(),
      "--scope-before",
      &before.root().to_string_lossy(),
      "--explain-scope",
      "App.vue:label",
    ]);
    let display = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{display}");
    assert!(display.contains("branch gate.value is false"), "{display}");
  }
}

#[test]
fn scope_before_compares_heatmap_threshold_but_not_formatting() {
  let source = r#"<script setup lang="ts">
import { computed, reactive } from 'vue'
const stats = reactive({ status: "ready", samples: 180, frameP95: 16 })
const label = computed(() => {
  const status = stats.status
  const samples = stats.samples
  if (status === "ready" && samples >= 120) return stats.frameP95
  return 0
})
</script>"#;
  let after = source.replace(">= 120", ">= 240");
  let formatting = source.replace(
    r#"status === "ready" && samples >= 120"#,
    "((status) === ('ready'))  &&\r\n   ((samples) >= (1.2e2))",
  );
  let before = TempProject::new("scope-before-heatmap", source);
  let moved = TempProject::new("scope-after-heatmap-format", &formatting);
  let diff = scope_diff_json(&before, &moved);
  assert_eq!(diff.pointer("/changes"), Some(&serde_json::json!([])), "{diff}");
  assert_eq!(diff.pointer("/uncompared_predicates"), Some(&serde_json::json!([])), "{diff}");
  let fraction = source.replace(">= 120", ">= 120.5");
  let fraction_after = TempProject::new("scope-after-fraction-threshold", &fraction);
  let fraction_diff = scope_diff_json(&before, &fraction_after);
  assert_eq!(
    fraction_diff.pointer("/changes/0/after_condition").and_then(Value::as_str),
    Some("stats.status === \"ready\" && stats.samples >= 120.5 is true"),
  );
  let after = TempProject::new("scope-after-heatmap-threshold", &after);
  let diff = scope_diff_json(&before, &after);
  assert_eq!(
    diff.pointer("/changes/0/property").and_then(Value::as_str),
    Some("frameP95"),
    "{diff}"
  );
  for (side, n) in [("before", 120), ("after", 240)] {
    let path = format!("/changes/0/{side}_condition");
    assert_eq!(
      diff.pointer(&path).and_then(Value::as_str),
      Some(format!("stats.status === \"ready\" && stats.samples >= {n} is true").as_str()),
      "{diff}"
    );
  }
}

#[test]
fn scope_before_abstains_on_unsupported_and_ambiguous_predicates() {
  let source = r"<script setup>
import { computed, ref } from 'vue'
const gate = ref(2)
const metric = ref(1)
const label = computed(() => gate.value + 1 > 0 ? metric.value : 0)
</script>";
  let model = TempProject::new("scope-unsupported", source);
  let changed = TempProject::new("scope-unsupported-after", &source.replace("+ 1", "+ 2"));
  for after in [&model, &changed] {
    let diff = scope_diff_json(&model, after);
    assert_eq!(diff.pointer("/changes"), Some(&serde_json::json!([])), "{diff}");
    assert_eq!(
      diff.pointer("/uncompared_predicates"),
      Some(&serde_json::json!(["metric.value"])),
      "{diff}"
    );
  }
  // The same lazy snapshot can feed both tests. Existing input spans are
  // intentionally deduplicated, so neither enclosing test may be singled out.
  let nested = source.replace(
    "gate.value + 1 > 0 ? metric.value : 0",
    "{ const snapshot = gate.value; if (snapshot > 0) { if (snapshot > 1) return metric.value; } return 0 }",
  );
  let before_nested = TempProject::new("scope-before-nested-predicate", &nested);
  let after_nested =
    TempProject::new("scope-after-nested-predicate", &nested.replace("> 1", "> 2"));
  let diff = scope_diff_json(&before_nested, &after_nested);
  assert_eq!(diff.pointer("/changes"), Some(&serde_json::json!([])), "{diff}");
  assert_eq!(
    diff.pointer("/uncompared_predicates"),
    Some(&serde_json::json!(["metric.value"])),
    "{diff}"
  );
  let two_reads = source.replace(
    "gate.value + 1 > 0 ? metric.value : 0",
    "{ if (gate.value > 0) return metric.value; if (gate.value > 1) return metric.value; return 0 }",
  );
  let before = TempProject::new("scope-ambiguous-predicate", &two_reads);
  let after = TempProject::new("scope-ambiguous-predicate-after", &two_reads.replace("> 1", "> 2"));
  let diff = scope_diff_json(&before, &after);
  assert_eq!(diff.pointer("/changes"), Some(&serde_json::json!([])), "{diff}");
  assert_eq!(
    diff.pointer("/uncompared_predicates"),
    Some(&serde_json::json!(["metric.value"])),
    "{diff}"
  );
}

#[test]
fn scope_before_attributes_direct_import_and_abstains_on_mutation() {
  let caller = "<script setup>\nimport { computed } from 'vue'\nimport { readFrame as getFrame } from './metrics'\nconst label = computed(() => getFrame())\n</script>";
  let helper = "import { reactive } from 'vue'\nconst stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })\nexport function readFrame() {\n const status = stats.status\n const samples = stats.samples\n if (status === 'ready' && samples >= 120) return stats.frameP95\n return 0\n}\n";
  let changed = helper.replace(">= 120", ">= 240");
  let before = TempProject::new("scope-direct-before", caller);
  let after = TempProject::new("scope-direct-after", caller);
  let _base = before.write_source("metrics.ts", helper);
  let _head = after.write_source("metrics.ts", &changed);
  let diff = scope_diff_json(&before, &after);
  assert_eq!(
    diff.pointer("/imported_helper/caller_module_id").and_then(Value::as_str),
    Some("App.vue"),
    "{diff}"
  );
  assert_eq!(
    diff.pointer("/imported_helper/definition_module_id").and_then(Value::as_str),
    Some("metrics.ts"),
    "{diff}"
  );
  for (path, position) in [
    ("before_call", caller.find("getFrame()")),
    ("after_definition", helper.find("function readFrame")),
    ("changes/0/after/0/span", changed.find("stats.frameP95")),
  ] {
    assert_eq!(
      diff.pointer(&format!("/imported_helper/{path}/offset")).and_then(Value::as_u64),
      position.map(|offset| offset as u64),
      "{diff}"
    );
  }
  for (side, value) in [("before", "120"), ("after", "240")] {
    let expected = format!("stats.status === \"ready\" && stats.samples >= {value} is true");
    assert_eq!(
      diff.pointer(&format!("/imported_helper/changes/0/{side}_condition")).and_then(Value::as_str),
      Some(expected.as_str()),
      "{diff}"
    );
  }
  let output = run(&[
    &after.root().to_string_lossy(),
    "--scope-before",
    &before.root().to_string_lossy(),
    "--explain-scope",
    "App.vue:label",
    "--no-cache",
  ]);
  let text = String::from_utf8_lossy(&output.stdout);
  assert!(
    output.status.success()
      && text.contains("getFrame() at App.vue:")
      && text.contains("definition at metrics.ts:"),
    "{text}"
  );

  let renamed = TempProject::new(
    "scope-direct-different-target",
    &caller.replace("./metrics", "./another-metrics"),
  );
  let _other = renamed.write_source("another-metrics.ts", &changed);
  let diff = scope_diff_json(&before, &renamed);
  assert!(diff.pointer("/imported_helper").is_none(), "{diff}");

  let without = TempProject::new("scope-direct-read-removed", caller);
  let _def = without.write_source("metrics.ts", &helper.replace("stats.frameP95", "16"));
  let diff = scope_diff_json(&before, &without);
  assert_eq!(
    diff.pointer("/imported_helper/changes/0/change").and_then(Value::as_str),
    Some("tracking_evidence_removed"),
    "{diff}"
  );

  for (other_caller, other_helper) in [
    (caller.to_owned(), format!("// shifted\n{}", helper.replace(">= 120", ">= (1.2e2)"))),
    (caller.to_owned(), format!("{changed}\nreadFrame = function () {{ return 42 }}\n")),
    (caller.replace("() => getFrame()", "(getFrame) => getFrame()"), changed.clone()),
    (caller.replace("() => getFrame()", "() => true ? getFrame() : 0"), changed.clone()),
    (
      caller.to_owned(),
      String::from("import { reactive } from 'vue'; export { readFrame } from './more'; namespace decoy { const stats = reactive({ status: 'ready', samples: 180, frameP95: 16 }); export function readFrame() { const status = stats.status; const samples = stats.samples; if (status === 'ready' && samples >= 240) return stats.frameP95; return 0 } }"),
    ),
    (caller.to_owned(), "export { readFrame } from './more'".into()),
    (caller.to_owned(), "import { readFrame as forward } from './more'; export function readFrame() { return forward() }".into()),
  ] {
    let other = TempProject::new("scope-direct-unknown", &other_caller);
    let _def = other.write_source("metrics.ts", &other_helper);
    let _potential_target = other.write_source("more.ts", &changed);
    let diff = scope_diff_json(&before, &other);
    assert!(diff.pointer("/imported_helper").is_none(), "{diff}");
  }
}

const STABLE_ARGUMENT_CALLER: &str = "<script setup>\nimport { computed, reactive } from 'vue'\nimport { readFrame as getFrame } from './metrics'\nconst stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })\nconst label = computed(() => getFrame(stats))\n</script>";
const STABLE_ARGUMENT_HELPER: &str = "export function readFrame(input) {\n const status = input.status\n const samples = input.samples\n if (status === 'ready' && samples >= 120) return input.frameP95\n return 0\n}";

#[test]
fn scope_before_maps_one_stable_reactive_argument_to_the_caller() {
  let caller = STABLE_ARGUMENT_CALLER;
  let helper = STABLE_ARGUMENT_HELPER;
  let changed = helper.replace("input", "sampleState").replace(">= 120", ">= 240");
  let before = TempProject::new("scope-argument-base", caller);
  let after = TempProject::new("scope-argument-head", caller);
  let _base = before.write_source("metrics.ts", helper);
  let _head = after.write_source("metrics.ts", &changed);
  let diff = scope_diff_json(&before, &after);
  for (path, expected) in [
    ("caller_module_id", "App.vue"),
    ("definition_module_id", "metrics.ts"),
    ("argument/caller_binding", "stats"),
    ("argument/before/parameter_name", "input"),
    ("argument/after/parameter_name", "sampleState"),
    ("changes/0/binding", "stats"),
    ("changes/0/property", "frameP95"),
    ("changes/0/before_condition", "stats.status === \"ready\" && stats.samples >= 120 is true"),
    ("changes/0/after_condition", "stats.status === \"ready\" && stats.samples >= 240 is true"),
  ] {
    assert_eq!(
      diff.pointer(&format!("/imported_helper/{path}")).and_then(Value::as_str),
      Some(expected),
      "{diff}"
    );
  }
  for (path, offset) in [
    ("argument/before/caller_declaration", caller.find("stats =")),
    ("argument/after/caller_use", caller.rfind("stats")),
    ("argument/before/parameter", helper.find("input")),
    ("argument/after/parameter", changed.find("sampleState")),
    ("changes/0/after/0/span", changed.find("sampleState.frameP95")),
  ] {
    assert_eq!(
      diff.pointer(&format!("/imported_helper/{path}/offset")).and_then(Value::as_u64),
      offset.map(|offset| offset as u64),
      "{diff}"
    );
  }
  let safe_template = TempProject::new(
    "scope-argument-template-computed-only",
    &format!("{caller}\n<template><span>{{{{ label }}}}</span></template>"),
  );
  let _safe_definition = safe_template.write_source("metrics.ts", &changed);
  let diff = scope_diff_json(&before, &safe_template);
  assert!(diff.pointer("/imported_helper/argument").is_some(), "{diff}");

  for (other_caller, other_helper) in [
    (format!("{caller}\n<template><Child :model=\"stats\" /></template>"), changed.clone()),
    (format!("{caller}\n<template><Child :stats /></template>"), changed.clone()),
    (format!("{caller}\n<template src=\"./template.html\"></template>"), changed.clone()),
    (format!("{caller}\n<template><Child v-on:click=\"f()\" /></template>"), changed.clone()),
    (format!("{caller}\n<style>.x {{ color: v-bind('send(stats)') }}</style>"), changed.clone()),
    (format!("{caller}\n<script>const independent = stats</script>"), changed.clone()),
    (caller.to_owned(), format!("// moved\n{}", helper.replace("input", "sampleState"))),
    (caller.replace("getFrame(stats)", "getFrame({ ...stats })"), changed.clone()),
    (caller.replace("getFrame(stats)", "getFrame(...[stats])"), changed.clone()),
    (caller.replace("const stats", "let stats"), changed.clone()),
    (caller.replace("const label", "stats.samples += 1\nconst label"), changed.clone()),
    (caller.replace("const label", "const escaped = stats\nconst label"), changed.clone()),
    (caller.replace("const label", "eval('stats.samples = 0')\nconst label"), changed.clone()),
    (caller.replace("const label", "send(stats)\nconst label"), changed.clone()),
    (caller.replace("samples: 180", "__v_skip: true, samples: 180"), changed.clone()),
    (caller.replace("samples: 180", "get samples() { return 180 }"), changed.clone()),
    (caller.to_owned(), changed.replace("(sampleState)", "(sampleState: UnknownRecord)")),
    (caller.to_owned(), changed.replace("(sampleState)", "(sampleState = {})")),
    (caller.to_owned(), changed.replace("(sampleState)", "(...sampleState)")),
    (caller.to_owned(), changed.replace("(sampleState)", "({ sampleState })")),
    (
      caller.to_owned(),
      changed.replace("const status", "sampleState.samples = 180\n const status"),
    ),
    (
      caller.to_owned(),
      changed.replace("const status", "const alias = sampleState\n const status"),
    ),
    (
      caller.to_owned(),
      changed.replace("const status", "delete sampleState.samples\n const status"),
    ),
    (caller.to_owned(), changed.replace("sampleState.samples", "sampleState[key]")),
  ] {
    let unknown = TempProject::new("scope-argument-unknown", &other_caller);
    let _def = unknown.write_source("metrics.ts", &other_helper);
    let diff = scope_diff_json(&before, &unknown);
    assert!(diff.pointer("/imported_helper").is_none(), "{diff}");
  }
}

#[test]
fn scope_before_warm_cache_preserves_sfc_argument_abstention() {
  let caller = STABLE_ARGUMENT_CALLER;
  let helper = STABLE_ARGUMENT_HELPER;
  let changed = helper.replace(">= 120", ">= 240");
  let before = TempProject::new("scope-argument-cache-base", caller);
  let _base = before.write_source("metrics.ts", helper);
  let cache = TempProject::new("scope-argument-cache", "");
  for (markup, expected) in [
    ("<span>{{ label }}</span>", true),
    ("<Child :model=\"stats\" />", false),
    ("<Child @click=\"handle(); handleAgain()\" />", false),
  ] {
    let after = TempProject::new(
      "scope-argument-cache-head",
      &format!("{caller}\n<template>{markup}</template>"),
    );
    let _head = after.write_source("metrics.ts", &changed);
    let run_cached = || {
      run(&[
        &after.root().to_string_lossy(),
        "--scope-before",
        &before.root().to_string_lossy(),
        "--explain-scope",
        "App.vue:label",
        "--cache-dir",
        &cache.root().to_string_lossy(),
        "--cache-stats",
        "--format",
        "json",
      ])
    };
    let cold = run_cached();
    let warm = run_cached();
    assert!(cold.status.success() && warm.status.success(), "{markup}");
    assert_eq!(cold.stdout, warm.stdout, "{markup}");
    let errors = String::from_utf8_lossy(&warm.stderr);
    assert!(
      errors.contains("vue-vet cache: hit") && errors.contains("base cache: hit"),
      "{errors}"
    );
    let diff = serde_json::from_slice::<Value>(&warm.stdout);
    assert_eq!(
      diff.as_ref().is_ok_and(|diff| diff.pointer("/imported_helper/argument").is_some()),
      expected,
      "{diff:?}"
    );
  }
}
