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

fn git(root: &Path, args: &[&str]) {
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
  assert!(
    output.is_ok_and(|output| output.status.success()),
    "fixture git command failed: {args:?}"
  );
}

#[expect(clippy::panic, reason = "subprocess and JSON failures must fail the integration test")]
fn vet(root: &Path, args: &[&str], expected: i32) -> Vec<Value> {
  let Ok(output) = Command::new(env!("CARGO_BIN_EXE_vue-vet"))
    .current_dir(root)
    .args([".", "--format", "json", "--no-cache"])
    .args(args)
    .output()
  else {
    panic!("failed to run vue-vet fixture");
  };
  assert_eq!(output.status.code(), Some(expected), "{}", String::from_utf8_lossy(&output.stdout));
  let report: Value = serde_json::from_slice(&output.stdout)
    .unwrap_or_else(|error| panic!("invalid fixture JSON: {error}"));
  report
    .get("diagnostics")
    .and_then(Value::as_array)
    .cloned()
    .unwrap_or_else(|| panic!("missing fixture diagnostics"))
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
  git(root, &["add", "."]);
  git(root, &["commit", "-m", "baseline commit"]);
  let producer = project.write_source("composables/useSearch.ts", REF);

  let full = vet(root, &["--baseline", "baseline.json", "--deny-warnings"], 1);
  assert_eq!(full.len(), 2, "full scan includes both unbaselined warnings");
  let diff_only = vet(root, &["--diff", "HEAD", "--deny-warnings"], 0);
  assert_eq!(diff_only, Vec::<Value>::new());

  let args = ["--baseline", "baseline.json", "--diff", "HEAD", "--deny-warnings"];
  let combined = vet(root, &args, 1);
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
  assert_eq!(fs::read_to_string(&producer).ok().as_deref(), Some(REF));

  // The narrow comparison fails closed on additions: no synthetic base state
  // is inferred when a changed source has no corresponding old blob.
  project.write_source("new.ts", "export const added = true\n");
  git(root, &["add", "new.ts"]);
  let unsupported = vet(root, &args, 0);
  assert_eq!(unsupported, Vec::<Value>::new());

  // A tracked unrelated edit does not surface a preexisting consumer finding
  // even when the user supplied a stale baseline that did not include it.
  project.write_source("unrelated.ts", "export const unrelated = 0\n");
  git(root, &["add", "."]);
  git(root, &["commit", "-m", "consumer finding now exists at HEAD"]);
  project.write_source("unrelated.ts", "export const unrelated = 1\n");
  let unrelated = vet(root, &args, 0);
  assert_eq!(unrelated, Vec::<Value>::new());
  let primary = vet(root, &["--diff", "HEAD", "--deny-warnings"], 0);
  assert_eq!(primary, Vec::<Value>::new());

  // Existing primary-line filtering is still the default even without a
  // baseline, independently of the extra counterfactual.
  project.write_source(
    "Unbaselined.vue",
    &LOCAL.replace("console.log(name.value)", "console.warn(name.value)"),
  );
  let primary = vet(root, &["--diff", "HEAD", "--deny-warnings"], 1);
  assert_eq!(primary.len(), 1);
  assert_eq!(
    primary.first().and_then(|value| value.get("file")).and_then(Value::as_str),
    Some("Unbaselined.vue")
  );
}
