use std::fmt::Write;

use super::helpers::{TempProject, Value, fs, git, run};

const INLINE: &str = r"
<script setup>
import { computed, reactive } from 'vue'
const stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })
const label = computed(() => {
  const status = stats.status
  const samples = stats.samples
  if (status === 'ready' && samples >= 120) return stats.frameP95
  return 0
})
</script>
<template><span>{{ label }}</span></template>
";
const EXTRACTED: &str = r"
<script setup>
import { computed, reactive } from 'vue'
import { readFrame as getFrame } from './metrics'
const stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })
const label = computed(() => getFrame(stats))
</script>
<template><span>{{ label }}</span></template>
";
const METRICS: &str = r"
export function readFrame(input) {
  const status = input.status
  const samples = input.samples
  if (status === 'ready' && samples >= 120) return input.frameP95
  return 0
}
";
const HOISTED: &str = r"
<script setup>
import { computed, reactive } from 'vue'
const stats = reactive({ status: 'ready', samples: 180, frameP95: 16 })
const frame = stats.frameP95
const label = computed(() => {
  const status = stats.status
  const samples = stats.samples
  if (status === 'ready' && samples >= 120) return frame
  return 0
})
</script>
<template><span>{{ label }}</span></template>
";
const OPAQUE: &str = "<script setup>\nimport { computed } from 'vue'\nconst label = computed(() => lookup())\n</script>";

#[expect(clippy::panic, reason = "malformed CLI output must fail the test")]
fn verify(base: &TempProject, head: &TempProject, code: i32) -> Value {
  let output = run(&[
    &head.root().to_string_lossy(),
    "--verify-reactivity-before",
    &base.root().to_string_lossy(),
    "--no-cache",
  ]);
  assert_eq!(
    output.status.code(),
    Some(code),
    "stdout={}\nstderr={}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  let Ok(value) = serde_json::from_slice(&output.stdout) else {
    panic!("expected JSON; got {}", String::from_utf8_lossy(&output.stdout))
  };
  value
}

fn str_at<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
  value.pointer(pointer).and_then(Value::as_str)
}

#[test]
fn verifies_actual_inline_extraction_and_rejects_hoisted_live_read() {
  let inline = TempProject::new("verify-inline", INLINE);
  let extracted = TempProject::new("verify-extracted", EXTRACTED);
  let hoisted = TempProject::new("verify-hoisted", HOISTED);
  let _extracted_helper = extracted.write_source("metrics.ts", METRICS);
  let _hoisted_helper = hoisted.write_source("metrics.ts", METRICS);
  for side in [&inline, &extracted, &hoisted] {
    let _noise = side.write_source("Opaque.vue", OPAQUE);
  }
  let formatted = TempProject::new(
    "verify-inline-formatted",
    &INLINE.replace("  const samples", "\n  const samples"),
  );
  let _unrelated = formatted.write_source("Opaque.vue", OPAQUE);
  let same = verify(&inline, &formatted, 0);
  assert_eq!(str_at(&same, "/status"), Some("unchanged_within_model"), "{same}");

  let same = verify(&inline, &extracted, 0);
  assert_eq!(str_at(&same, "/status"), Some("unchanged_within_model"), "{same}");
  assert_eq!(same.pointer("/model_complete").and_then(Value::as_bool), Some(true), "{same}");
  assert_eq!(str_at(&same, "/scopes/0/before_source/module_id"), Some("App.vue"), "{same}");
  assert_eq!(str_at(&same, "/scopes/0/after_source/module_id"), Some("metrics.ts"), "{same}");
  let changed = verify(&extracted, &hoisted, 1);
  assert_eq!(str_at(&changed, "/status"), Some("changed"), "{changed}");
  let scope = &changed;
  assert_eq!(str_at(scope, "/scopes/0/status"), Some("changed"), "{changed}");
  assert_eq!(str_at(scope, "/scopes/0/before_source/module_id"), Some("metrics.ts"), "{changed}");
  assert_eq!(str_at(scope, "/scopes/0/after_source/module_id"), Some("App.vue"), "{changed}");
  assert_eq!(str_at(scope, "/scopes/0/changes/0/binding"), Some("stats"), "{changed}");
  assert_eq!(str_at(scope, "/scopes/0/changes/0/property"), Some("frameP95"), "{changed}");
  assert_eq!(
    str_at(scope, "/scopes/0/changes/0/change"),
    Some("tracking_evidence_removed"),
    "{changed}"
  );
  assert!(
    scope.pointer("/scopes/0/changes/0/before/0/span/offset").and_then(Value::as_u64).is_some(),
    "{changed}"
  );
}

#[test]
fn verifies_changed_helper_only_and_abstains_for_known_unfollowed_downstream() {
  let before = TempProject::new("verify-import-before", EXTRACTED);
  let after = TempProject::new("verify-import-after", EXTRACTED);
  let _before_helper = before.write_source("metrics.ts", METRICS);
  let _after_helper = after.write_source("metrics.ts", &METRICS.replace(">= 120", ">= 240"));
  let changed = verify(&before, &after, 1);
  assert_eq!(str_at(&changed, "/scopes/0/module_id"), Some("App.vue"), "{changed}");
  assert!(str_at(&changed, "/scopes/0/changes/0/before_condition").is_some(), "{changed}");
  assert!(str_at(&changed, "/scopes/0/changes/0/after_condition").is_some(), "{changed}");

  let comment = TempProject::new("verify-import-comment", EXTRACTED);
  let _comment_helper = comment.write_source("metrics.ts", &format!("// moved\n{METRICS}"));
  let same = verify(&before, &comment, 0);
  assert_eq!(str_at(&same, "/status"), Some("unchanged_within_model"), "{same}");
  for side in [&before, &comment] {
    let _downstream = side.write_source("Dashboard.ts", "import './App.vue'\nexport const n = 1\n");
  }
  let unknown = verify(&before, &comment, 2);
  assert_eq!(str_at(&unknown, "/status"), Some("unknown"), "{unknown}");
  assert!(unknown.to_string().contains("unsupported_or_downstream_dependency"), "{unknown}");

  let escape_base = TempProject::new("verify-escape-base", EXTRACTED);
  let escape_head = TempProject::new("verify-escape-head", EXTRACTED);
  let _base_helper = escape_base.write_source("metrics.ts", METRICS);
  let _head_helper = escape_head.write_source("metrics.ts", &format!("// moved\n{METRICS}"));
  for side in [&escape_base, &escape_head] {
    let _escape = side.write_source(
      "Exported.ts",
      "import { readFrame } from './metrics'\nexport const value = readFrame(globalThis.stats)\n",
    );
  }
  let unknown = verify(&escape_base, &escape_head, 2);
  assert!(unknown.to_string().contains("direct_import_effect_unproven"), "{unknown}");
}

#[test]
fn abstains_on_dynamic_unpaired_skipped_and_truncated_patches() {
  let before = TempProject::new("verify-unknown-base", INLINE);
  let opaque = TempProject::new("verify-unknown-dynamic", OPAQUE);
  let renamed = TempProject::new("verify-unknown-unpaired", &INLINE.replace("label", "renamed"));
  let dynamic = verify(&before, &opaque, 2);
  assert!(dynamic.to_string().contains("incomplete_scope"), "{dynamic}");
  let unpaired = verify(&before, &renamed, 2);
  assert!(unpaired.to_string().contains("missing_or_ambiguous_counterpart"), "{unpaired}");

  let skipped = TempProject::new("verify-skipped", INLINE);
  let _ignored_base = before.write_source("bad.ts", "export const counter = 1\n");
  let _ignored_head = skipped.write_source("bad.ts", "export const counter = 2\n");
  for side in [&before, &skipped] {
    let _ignore = side.write_source(".gitignore", "bad.ts\n");
  }
  let unknown = verify(&before, &skipped, 2);
  assert!(unknown.to_string().contains("bad.ts"), "{unknown}");
  let wide = TempProject::new("verify-many-files", INLINE);
  for index in 0..65 {
    let _file = wide.write_source(&format!("f{index}.ts"), "export const a = 1\n");
  }
  let truncated = verify(&before, &wide, 2);
  assert_eq!(truncated.pointer("/truncated").and_then(Value::as_bool), Some(true), "{truncated}");
  assert!(truncated.to_string().contains("affected_file_limit"), "{truncated}");

  let mut many_scopes =
    String::from("<script setup>\nimport { computed, ref } from 'vue'\nconst n=ref(0)\n");
  for index in 0..129 {
    let _written = writeln!(many_scopes, "const label{index}=computed(() => n.value + {index})");
  }
  many_scopes.push_str("</script>");
  let scope_before = TempProject::new("verify-scope-limit-before", &many_scopes);
  let scope_after =
    TempProject::new("verify-scope-limit-after", &format!("<!-- moved -->{many_scopes}"));
  let truncated = verify(&scope_before, &scope_after, 2);
  assert_eq!(truncated.pointer("/truncated").and_then(Value::as_bool), Some(true), "{truncated}");
  assert!(truncated.to_string().contains("affected_scope_limit"), "{truncated}");
}

#[test]
#[expect(clippy::panic, reason = "temporary worktree setup must fail the test with the I/O error")]
fn compares_live_git_worktree_including_untracked_helpers() {
  let head = TempProject::new("verify-git-head", INLINE);
  git(head.root(), &["init"]);
  git(head.root(), &["add", "App.vue"]);
  git(head.root(), &["commit", "-m", "inline tracking scope"]);
  let base = TempProject::new("verify-git-base", INLINE);
  if let Err(error) = fs::remove_file(base.source_path()) {
    panic!("cannot clear the temporary baseline fixture: {error}");
  }
  let base_path = base.root().to_string_lossy();
  git(head.root(), &["worktree", "add", "--detach", &base_path, "HEAD"]);

  let _root = head.write_source("App.vue", EXTRACTED);
  let _helper = head.write_source("metrics.ts", METRICS);
  let status = git(head.root(), &["status", "--porcelain", "--untracked-files=all"]);
  assert!(status.lines().any(|line| line == "?? metrics.ts"), "{status}");
  let untracked = verify(&base, &head, 0);
  assert_eq!(str_at(&untracked, "/scopes/0/after_source/module_id"), Some("metrics.ts"));

  git(head.root(), &["add", "metrics.ts"]);
  let staged = verify(&base, &head, 0);
  assert_eq!(untracked, staged, "staging identical bytes cannot change worktree verification");
}
