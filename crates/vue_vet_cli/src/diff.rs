//! A conservative counterfactual for diagnostics that only surface in consumers.
use std::{collections::BTreeMap, fs, path::Path, process::Command};

use vue_vet_cache::{Baseline, ChangedLines};
use vue_vet_core::{Diagnostic, ScanSummary};
use vue_vet_session::{AnalysisSnapshot, ChangeSet, ProjectSession};

pub struct UpstreamComparison {
  pub base_commit: String,
  pub single_restored_source: Option<String>,
  pub diagnostics: Vec<Diagnostic>,
}

struct BaseSources {
  commit: String,
  single_restored_source: Option<String>,
  overlays: ChangeSet,
}

const UPSTREAM_SENSITIVE_RULE: &str = "vue-vet/reactivity/no-after-await-watch-effect-dependency";

/// The caller has already applied the user baseline. Use the ordinary changed-line
/// filter unless a complete comparison proves a supported finding is newly present.
pub fn compare_upstream(
  session: &ProjectSession,
  snapshot: &AnalysisSnapshot,
  changed: &ChangedLines,
  reference: &str,
) -> Option<UpstreamComparison> {
  if !snapshot.complete() || changed.files.is_empty() {
    return None;
  }

  let mut candidates = ScanSummary {
    files_scanned: snapshot.summary.files_scanned,
    diagnostics: snapshot
      .summary
      .diagnostics
      .iter()
      .filter(|finding| {
        finding.rule_id == UPSTREAM_SENSITIVE_RULE
          && !changed.files.contains_key(finding.file.as_str())
      })
      .cloned()
      .collect(),
    score: 100,
  };
  if candidates.diagnostics.is_empty() {
    return None;
  }
  let sources = base_sources(session.workspace_root(), snapshot, changed, reference)?;

  // At this point all report data is in the head snapshot. This terminal-only
  // compare changes in-memory inputs, not worktree files, and no caller gets
  // the counterfactual snapshot as the report.
  session.apply_changes(sources.overlays).ok()?;
  let base = session.analyze_affected().ok()?;
  if !base.complete() {
    return None;
  }
  candidates
    .diagnostics
    .retain(|finding| base.coverage.analyzed_source_files.contains(&finding.file));
  let diagnostics = Baseline::from_summary(&base.summary).filter(candidates).diagnostics;
  (!diagnostics.is_empty()).then_some(UpstreamComparison {
    base_commit: sources.commit,
    single_restored_source: sources.single_restored_source,
    diagnostics,
  })
}

fn base_sources(
  root: &Path,
  snapshot: &AnalysisSnapshot,
  changed: &ChangedLines,
  reference: &str,
) -> Option<BaseSources> {
  // Git lists repository-relative paths, while the scan names workspace-relative
  // paths. Only compare when both roots coincide; never guess a path identity.
  if !git(root, &["rev-parse", "--show-prefix"])?.trim_end().is_empty() {
    return None;
  }
  let commit =
    git(root, &["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")])?;
  let commit = commit.trim_end();
  if !matches!(commit.len(), 40 | 64) || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
    return None;
  }
  // Require only modified, already analyzed source files. In particular do not
  // treat an unresolved import (added/deleted/renamed target), changed config,
  // or a non-UTF-8 Git path/blob as semantic proof that a finding was absent.
  let paths = git(
    root,
    &[
      "diff",
      "--no-ext-diff",
      "--no-renames",
      "--diff-filter=M",
      "--name-only",
      "-z",
      commit,
      "--",
    ],
  )?;
  let paths = paths.split_terminator('\0').collect::<Vec<_>>();
  if paths.len() != changed.files.len()
    || paths.iter().any(|path| {
      !changed.files.contains_key(*path)
        || !snapshot.analyzed_files.iter().any(|analyzed| analyzed == path)
        || !fs::symlink_metadata(root.join(path)).is_ok_and(|entry| entry.is_file())
    })
  {
    return None;
  }

  // Take the path from the validated inputs, not naïve import reachability.
  let single_restored_source = match paths.as_slice() {
    [path] => Some((*path).to_owned()),
    _ => None,
  };
  let mut files = BTreeMap::new();
  for path in paths {
    let source = git(root, &["cat-file", "blob", &format!("{commit}:{path}")])?;
    files.insert(root.join(path), Some(source));
  }
  Some(BaseSources { commit: commit.into(), single_restored_source, overlays: ChangeSet { files } })
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
  let output = Command::new("git").current_dir(root).args(args).output().ok()?;
  if !output.status.success() {
    return None;
  }
  String::from_utf8(output.stdout).ok()
}
