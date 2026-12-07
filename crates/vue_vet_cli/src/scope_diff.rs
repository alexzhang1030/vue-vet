//! Compare the existing static evidence for one named scope in two checkouts.
use std::fmt::Write;

use serde::Serialize;

use vue_vet_core::{ReactiveGuardFact, ReactiveGuardRole, ScopeExplain, ScopeExplainDep};

#[derive(Serialize)]
pub struct ScopeDiff<'a> {
  schema_version: u8,
  module_id: &'a str,
  kind: &'a str,
  binding: &'a str,
  before: &'a ScopeExplain,
  after: &'a ScopeExplain,
  /// Paths whose name embeds a generated source offset cannot be paired.
  unpaired_offset_paths: bool,
  changes: Vec<PathChange<'a>>,
  /// Conditional read paths whose predicate evidence could not be compared.
  uncompared_predicates: Vec<&'a str>,
}

type ReadList<'a> = Vec<&'a ScopeExplainDep>;
fn unpairable(read: &ScopeExplainDep) -> bool {
  read.binding.contains('@') || read.guard_evidence.iter().any(|guard| guard.binding.contains('@'))
}

fn take_path<'a>(rows: &mut &'a [ScopeExplainDep], path: &str) -> &'a [ScopeExplainDep] {
  let count = rows.iter().take_while(|read| read.path == path).count();
  let (current, rest) = rows.split_at(count);
  *rows = rest;
  current
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Change {
  TrackingEvidenceAdded,
  TrackingEvidenceRemoved,
  EvidenceChanged,
  Unknown,
}

impl Change {
  const fn label(self) -> &'static str {
    match self {
      Self::TrackingEvidenceAdded => "tracking evidence added",
      Self::TrackingEvidenceRemoved => "tracking evidence removed",
      Self::EvidenceChanged => "evidence changed",
      Self::Unknown => {
        "unknown (the side without tracking evidence is incomplete or has unpaired paths)"
      }
    }
  }
}

#[derive(Serialize)]
struct PathChange<'a> {
  binding: &'a str,
  property: Option<&'a str>,
  change: Change,
  before: ReadList<'a>,
  after: ReadList<'a>,
}

// The opt-in compare path is not part of a normal scan.
#[cold]
pub fn compare<'a>(
  before: &'a [ScopeExplain],
  after: &'a [ScopeExplain],
) -> Result<ScopeDiff<'a>, &'static str> {
  let ([before], [after]) = (before, after) else {
    return Err(
      "--scope-before requires one matching scope in each checkout; use file.vue:binding",
    );
  };
  let Some(binding) = after.binding.as_deref() else {
    return Err("--scope-before requires a named scope; anonymous scopes cannot be paired");
  };
  if before.binding.as_deref() != Some(binding)
    || before.module_id != after.module_id
    || before.kind != after.kind
    || before.callee != after.callee
  {
    return Err("--scope-before requires the same module, binding, scope kind and callee");
  }

  let before_unpaired = before.tracks.iter().chain(&before.does_not_track).any(unpairable);
  let after_unpaired = after.tracks.iter().chain(&after.does_not_track).any(unpairable);
  let mut changes = Vec::new();
  let mut uncompared_predicates = Vec::new();

  // The explain payload already sorts each read list by path. Merge their
  // frontiers so the comparison doesn't build a second sorted index.
  let mut streams = [
    before.tracks.as_slice(),
    before.does_not_track.as_slice(),
    after.tracks.as_slice(),
    after.does_not_track.as_slice(),
  ];
  while let Some(path) = streams.iter().filter_map(|s| s.first()).map(|r| r.path.as_str()).min() {
    let [old_tracks, old_nontracking, new_tracks, new_nontracking] =
      streams.each_mut().map(|rows| take_path(rows, path));
    let old = [old_tracks, old_nontracking];
    let new = [new_tracks, new_nontracking];
    let mut reads = old.into_iter().chain(new).flatten();
    let Some(first) = reads.next() else { continue };
    if unpairable(first) || reads.any(unpairable) {
      continue;
    }
    let (change, predicate_unknown) = change_for(
      old,
      new,
      before.analysis_complete && !before_unpaired,
      after.analysis_complete && !after_unpaired,
    );
    if predicate_unknown {
      uncompared_predicates.push(path);
    }
    if let Some(change) = change {
      changes.push(PathChange {
        binding: &first.binding,
        property: first.property.as_deref(),
        change,
        before: old.into_iter().flatten().collect(),
        after: new.into_iter().flatten().collect(),
      });
    }
  }
  Ok(ScopeDiff {
    schema_version: 2,
    module_id: &after.module_id,
    kind: &after.kind,
    binding,
    before,
    after,
    unpaired_offset_paths: before_unpaired || after_unpaired,
    changes,
    uncompared_predicates,
  })
}

fn change_for(
  before: [&[ScopeExplainDep]; 2],
  after: [&[ScopeExplainDep]; 2],
  before_complete: bool,
  after_complete: bool,
) -> (Option<Change>, bool) {
  if includes_evidence(before, after) && includes_evidence(after, before) {
    let (changed, unknown) = predicate_change(before[0], after[0]);
    return (changed.then_some(Change::EvidenceChanged), unknown);
  }
  let [before_tracked, _] = before;
  let [after_tracked, _] = after;
  (
    match (before_tracked.is_empty(), after_tracked.is_empty()) {
      (true, false) => {
        Some(if before_complete { Change::TrackingEvidenceAdded } else { Change::Unknown })
      }
      (false, true) => {
        Some(if after_complete { Change::TrackingEvidenceRemoved } else { Change::Unknown })
      }
      _ => Some(Change::EvidenceChanged),
    },
    false,
  )
}

/// Compare facts without byte offsets or wording; moving lines is not a dependency change.
fn includes_evidence(left: [&[ScopeExplainDep]; 2], right: [&[ScopeExplainDep]; 2]) -> bool {
  left.into_iter().flatten().all(|a| {
    right
      .into_iter()
      .flatten()
      .any(|b| a.reason == b.reason && includes_guards(a, b) && includes_guards(b, a))
  })
}

fn includes_guards(left: &ScopeExplainDep, right: &ScopeExplainDep) -> bool {
  left.guard_evidence.iter().all(|a| {
    right
      .guard_evidence
      .iter()
      .any(|b| a.binding == b.binding && a.property == b.property && a.role == b.role)
  })
}

/// Only claim a predicate edit for one read on each side, with a complete
/// pairing of its modeled branch inputs. Existing kind/role claims are
/// independent, and do not require this extra evidence.
fn predicate_change(before: &[ScopeExplainDep], after: &[ScopeExplainDep]) -> (bool, bool) {
  let has_branch = before
    .iter()
    .chain(after)
    .flat_map(|read| &read.guard_evidence)
    .any(|guard| guard.role == ReactiveGuardRole::BranchTest);
  if !has_branch {
    return (false, false);
  }
  let ([before], [after]) = (before, after) else {
    return (false, true);
  };
  let mut changed = false;
  for guard in
    before.guard_evidence.iter().filter(|guard| guard.role == ReactiveGuardRole::BranchTest)
  {
    let mut corresponding =
      after.guard_evidence.iter().filter(|candidate| same_branch_input(guard, candidate));
    let Some(other) = corresponding.next() else {
      return (false, true);
    };
    if corresponding.next().is_some()
      || before
        .guard_evidence
        .iter()
        .filter(|candidate| same_branch_input(guard, candidate))
        .count()
        != 1
    {
      return (false, true);
    }
    let Some((old, new)) = branch_evidence(guard).zip(branch_evidence(other)) else {
      return (false, true);
    };
    changed |= old != new;
  }
  (changed, false)
}

fn same_branch_input(left: &ReactiveGuardFact, right: &ReactiveGuardFact) -> bool {
  right.role == ReactiveGuardRole::BranchTest
    && left.binding == right.binding
    && left.property == right.property
}

fn branch_evidence(guard: &ReactiveGuardFact) -> Option<(&str, bool)> {
  let condition = guard.condition.as_ref()?;
  Some((condition.predicate.as_deref()?, condition.expected))
}

impl ScopeDiff<'_> {
  #[cold]
  pub fn render_json(&self) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(self)
  }

  #[cold]
  pub fn render_text(&self) -> String {
    let mut text =
      format!("static tracking changes: {}:{} ({})\n", self.module_id, self.binding, self.kind);
    for (label, scope) in [("before", self.before), ("after", self.after)] {
      if !scope.analysis_complete {
        let _write = writeln!(text, "{label} has analysis gaps: {}", scope.summary);
        for gap in &scope.evaluation_gaps {
          let _write =
            writeln!(text, "  unmodeled evaluation at {}:{}", gap.span.line, gap.span.column);
        }
      }
    }
    if self.unpaired_offset_paths {
      text.push_str("Paths with generated offset identities were not compared.\n");
    }
    for path in &self.uncompared_predicates {
      let _write =
        writeln!(text, "{path}: predicate comparison unknown (unsupported or ambiguous)");
    }
    if self.changes.is_empty() {
      text.push_str("No difference in comparable static evidence.\n");
    }
    for change in &self.changes {
      let property = change.property.map_or_else(String::new, |name| format!(".{name}"));
      let _write = writeln!(text, "{}{property}: {}", change.binding, change.change.label());
      for (label, reads) in [("before", &change.before), ("after", &change.after)] {
        if reads.is_empty() {
          let _write = writeln!(text, "  {label}: no modeled read");
        }
        for read in reads {
          let _write = write!(
            text,
            "  {label} {}:{} — {}",
            read.span.line, read.span.column, read.reason_label
          );
          let mut last_condition_span = None;
          for guard in &read.guard_evidence {
            let property =
              guard.property.as_ref().map_or_else(String::new, |name| format!(".{name}"));
            let _write = write!(
              text,
              "; guard {}{property} at {}:{}",
              guard.binding, guard.span.line, guard.span.column
            );
            if let Some(condition) = &guard.condition
              && let Some(predicate) = &condition.predicate
              && last_condition_span != Some(condition.span)
            {
              let _write = write!(
                text,
                "; branch {predicate} is {} at {}:{}",
                condition.expected, condition.span.line, condition.span.column
              );
              last_condition_span = Some(condition.span);
            }
          }
          text.push('\n');
        }
      }
    }
    text
  }
}
