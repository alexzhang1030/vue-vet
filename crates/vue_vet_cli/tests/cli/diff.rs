use std::path::Path;

use super::helpers::{Command, TempProject, Value, fs};

const RULE: &str = "vue-vet/reactivity/no-after-await-watch-effect-dependency";
const CONSUMER: &str = r"<script setup lang='ts'>
import { ref, watchEffect } from 'vue'
import { useSearch } from './composables'
const query = useSearch()
const submitted = ref('')
watchEffect(async () => {
  await Promise.resolve()
  submitted.value = query.value
})
</script>
<template><p>{{ submitted }}</p></template>";
const LOCAL: &str = r"<script setup lang='ts'>
import { ref, watchEffect } from 'vue'
const name = ref('first')
watchEffect(async () => {
  await Promise.resolve()
  console.log(name.value)
})
</script>
<template><p>Local</p></template>";
const PLAIN: &str = "export const useSearch = () => ({ value: 'first' })\n";
const REF: &str = "import { ref } from 'vue'\nexport const useSearch = () => ref('first')\n";

fn git(root: &Path, args: &[&str]) -> String {
  let output = Command::new("git")
    .current_dir(root)
    .args([
      "-c",
      "user.name=Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "-c",
      "commit.gpgsign=false",
    ])
    .args(args)
    .output();
  let output = output.ok().filter(|output| output.status.success());
  assert!(output.is_some(), "fixture git command failed: {args:?}");
  output.map_or_else(String::new, |output| String::from_utf8_lossy(&output.stdout).trim().into())
}

#[expect(clippy::panic, reason = "subprocess failure must fail the integration test")]
fn vet_output(root: &Path, format: &str, args: &[&str], expected: i32) -> Vec<u8> {
  let Ok(output) = Command::new(env!("CARGO_BIN_EXE_vue-vet"))
    .current_dir(root)
    .args([".", "--format", format, "--no-cache"])
    .args(args)
    .output()
  else {
    panic!("failed to run vue-vet fixture");
  };
  assert_eq!(output.status.code(), Some(expected), "{}", String::from_utf8_lossy(&output.stdout));
  output.stdout
}

#[expect(clippy::panic, reason = "invalid JSON must fail the integration test")]
fn vet_report(root: &Path, args: &[&str], expected: i32) -> Value {
  serde_json::from_slice(&vet_output(root, "json", args, expected))
    .unwrap_or_else(|error| panic!("invalid fixture JSON: {error}"))
}

#[expect(clippy::panic, reason = "missing diagnostics must fail the integration test")]
fn diagnostics(report: &Value) -> &[Value] {
  report
    .get("diagnostics")
    .and_then(Value::as_array)
    .map_or_else(|| panic!("missing fixture diagnostics"), Vec::as_slice)
}

fn vet(root: &Path, args: &[&str], expected: i32) -> Vec<Value> {
  diagnostics(&vet_report(root, args, expected)).to_vec()
}

fn setup(project: &TempProject, producer: &str) {
  project.write_source("composables/index.ts", "export { useSearch } from './useSearch'\n");
  project.write_source("composables/useSearch.ts", producer);
  project.write_source("Legacy.vue", LOCAL);
  project.write_source(
    "vue-vet.toml",
    "version = 1\npractice = false\n[rules]\n\"vue-vet/project/unresolved-import\" = \"off\"\n",
  );
  git(project.root(), &["init"]);
}

#[test]
fn combined_diff_and_baseline_detect_new_unchanged_consumer_warning() {
  let project = TempProject::new("diff-upstream", CONSUMER);
  setup(&project, PLAIN);
  let root = project.root();
  vet(root, &["--write-baseline", "baseline.json"], 0);
  // Leave an existing finding outside the saved baseline. Only comparing
  // against the real diff base can distinguish it from the new consumer issue.
  project.write_source("Unbaselined.vue", LOCAL);
  project.write_source("context.ts", "export const context = 0\n");
  git(root, &["add", "."]);
  git(root, &["commit", "-m", "baseline commit"]);
  let producer = project.write_source("composables/useSearch.ts", REF);

  let full_report = vet_report(root, &["--baseline", "baseline.json", "--deny-warnings"], 1);
  assert!(
    full_report.get("diff_comparison").is_none(),
    "baseline-only scans did not compare Git source"
  );
  let full = diagnostics(&full_report);
  assert_eq!(full.len(), 2, "full scan includes both unbaselined warnings");
  let diff_only = vet(root, &["--diff", "HEAD", "--deny-warnings"], 0);
  assert_eq!(diff_only, Vec::<Value>::new());

  let args = ["--baseline", "baseline.json", "--diff", "HEAD", "--deny-warnings"];
  let combined_report = vet_report(root, &args, 1);
  let combined = diagnostics(&combined_report);
  assert_eq!(combined.len(), 1, "only the new consumer finding survives");
  let finding = combined.first();
  assert_eq!(finding.and_then(|value| value.get("rule_id")).and_then(Value::as_str), Some(RULE));
  assert_eq!(finding.and_then(|value| value.get("file")).and_then(Value::as_str), Some("App.vue"));
  assert_eq!(
    finding.and_then(|value| value.pointer("/span/line")).and_then(Value::as_u64),
    Some(8)
  );
  assert!(
    finding.is_some_and(|value| full.contains(value)),
    "normal finding identity is unchanged"
  );
  let base_commit = git(root, &["rev-parse", "HEAD"]);
  let comparison = combined_report.get("diff_comparison");
  assert_eq!(
    comparison.and_then(|value| value.get("base_commit")).and_then(Value::as_str),
    Some(base_commit.as_str())
  );
  assert_eq!(
    combined_report.pointer("/diff_comparison/single_restored_source").and_then(Value::as_str),
    Some("composables/useSearch.ts")
  );
  let finding_id = finding.and_then(|value| value.get("id"));
  let compared_ids =
    comparison.and_then(|value| value.get("finding_ids")).and_then(Value::as_array);
  assert_eq!(compared_ids.map(Vec::len), Some(1));
  assert_eq!(compared_ids.and_then(|ids| ids.first()), finding_id);
  assert!(finding_id.is_some(), "comparison must point at the unchanged stable JSON id");
  let text = vet_output(root, "text", &args, 1);
  let text = String::from_utf8_lossy(&text);
  assert!(text.contains(&format!("Diff comparison (base {base_commit}):")), "{text}");
  assert!(
    text.contains("App.vue:8:21: finding in unchanged file; not reproduced with Git base source"),
    "{text}"
  );
  assert!(
    text.contains("Only source restored to Git base: \"composables/useSearch.ts\""),
    "{text}"
  );
  assert_eq!(fs::read_to_string(&producer).ok().as_deref(), Some(REF));

  // Both tracked files are restored together. The regression still survives
  // the gate, but the report must not guess which of the two files mattered.
  project.write_source("context.ts", "export const context = 1\n");
  let multi = vet_report(root, &args, 1);
  assert_eq!(diagnostics(&multi), combined);
  assert_eq!(
    multi.pointer("/diff_comparison/finding_ids"),
    combined_report.pointer("/diff_comparison/finding_ids")
  );
  assert!(
    multi.pointer("/diff_comparison/single_restored_source").is_none(),
    "joint comparison must not name an individual source"
  );
  let multi_text = vet_output(root, "text", &args, 1);
  let multi_text = String::from_utf8_lossy(&multi_text);
  assert!(multi_text.contains("Diff comparison (base "), "{multi_text}");
  assert!(!multi_text.contains("Only source restored"), "{multi_text}");
  project.write_source("context.ts", "export const context = 0\n");

  // The narrow comparison fails closed on additions: no synthetic base state
  // is inferred when a changed source has no corresponding old blob.
  project.write_source("new.ts", "export const added = true\n");
  git(root, &["add", "new.ts"]);
  let unsupported = vet_report(root, &args, 0);
  assert!(diagnostics(&unsupported).is_empty(), "unsupported diff must use ordinary filtering");
  assert!(unsupported.get("diff_comparison").is_none(), "unsupported diff cannot carry evidence");

  // A tracked unrelated edit does not surface a preexisting consumer finding
  // even when the user supplied a stale baseline that did not include it.
  project.write_source("unrelated.ts", "export const unrelated = 0\n");
  git(root, &["add", "."]);
  git(root, &["commit", "-m", "consumer finding now exists at HEAD"]);
  project.write_source("unrelated.ts", "export const unrelated = 1\n");
  let unrelated = vet_report(root, &args, 0);
  assert!(diagnostics(&unrelated).is_empty(), "old finding must not be reported");
  assert!(
    unrelated.get("diff_comparison").is_none(),
    "old finding cannot carry comparison evidence"
  );
  let primary = vet(root, &["--diff", "HEAD", "--deny-warnings"], 0);
  assert_eq!(primary, Vec::<Value>::new());

  // Existing primary-line filtering is still the default even without a
  // baseline, independently of the extra counterfactual.
  project.write_source(
    "Unbaselined.vue",
    &LOCAL.replace("console.log(name.value)", "console.warn(name.value)"),
  );
  let primary_report = vet_report(root, &args, 1);
  assert!(
    primary_report.get("diff_comparison").is_none(),
    "ordinary changed lines are not comparator evidence"
  );
  let primary = diagnostics(&primary_report);
  assert_eq!(primary.len(), 1);
  assert_eq!(
    primary.first().and_then(|value| value.get("file")).and_then(Value::as_str),
    Some("Unbaselined.vue")
  );
}
