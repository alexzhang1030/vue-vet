//! Compare the existing static evidence for one named scope in two checkouts.
use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write,
};

use vue_vet_core::{ScopeExplain, ScopeExplainDep, ScopeTrackReason};

pub struct ScopeDiff<'a> {
  module_id: &'a str,
  kind: &'a str,
  binding: &'a str,
  before: &'a ScopeExplain,
  after: &'a ScopeExplain,
  /// Paths whose name embeds a generated source offset cannot be paired.
  unpaired_offset_paths: bool,
  changes: Vec<PathChange<'a>>,
}

type ReadList<'a> = Vec<&'a ScopeExplainDep>;
type PathKey<'a> = (&'a str, Option<&'a str>);

#[derive(Clone, Copy)]
enum Change {
  TrackingEvidenceAdded,
  TrackingEvidenceRemoved,
  EvidenceChanged,
  Unknown,
}

impl Change {
  const fn code(self) -> &'static str {
    match self {
      Self::TrackingEvidenceAdded => "tracking_evidence_added",
      Self::TrackingEvidenceRemoved => "tracking_evidence_removed",
      Self::EvidenceChanged => "evidence_changed",
      Self::Unknown => "unknown",
    }
  }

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

struct PathChange<'a> {
  binding: &'a str,
  property: Option<&'a str>,
  change: Change,
  before: ReadList<'a>,
  after: ReadList<'a>,
}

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

  let mut paths = BTreeMap::<PathKey<'a>, (ReadList<'a>, ReadList<'a>)>::new();
  let mut excluded = BTreeSet::new();
  let (mut before_unpaired, mut after_unpaired) = (false, false);
  for (scope, unpaired, is_after) in
    [(before, &mut before_unpaired, false), (after, &mut after_unpaired, true)]
  {
    for read in scope.tracks.iter().chain(&scope.does_not_track) {
      let key = (read.binding.as_str(), read.property.as_deref());
      if read.binding.contains('@')
        || read.guard_evidence.iter().any(|guard| guard.binding.contains('@'))
      {
        excluded.insert(key);
        *unpaired = true;
        continue;
      }
      let (before, after) = paths.entry(key).or_default();
      if is_after {
        after.push(read);
      } else {
        before.push(read);
      }
    }
  }

  let changes = paths
    .into_iter()
    .filter(|(key, _)| !excluded.contains(key))
    .filter_map(|((binding, property), (old, new))| {
      let change = change_for(
        &old,
        &new,
        before.analysis_complete && !before_unpaired,
        after.analysis_complete && !after_unpaired,
      )?;
      Some(PathChange { binding, property, change, before: old, after: new })
    })
    .collect();
  Ok(ScopeDiff {
    module_id: &after.module_id,
    kind: &after.kind,
    binding,
    before,
    after,
    unpaired_offset_paths: before_unpaired || after_unpaired,
    changes,
  })
}

const fn is_tracked(read: &ScopeExplainDep) -> bool {
  matches!(read.reason, ScopeTrackReason::Unconditional | ScopeTrackReason::Conditional)
}

fn change_for(
  before: &[&ScopeExplainDep],
  after: &[&ScopeExplainDep],
  before_complete: bool,
  after_complete: bool,
) -> Option<Change> {
  if evidence_key(before) == evidence_key(after) {
    return None;
  }
  match (before.iter().any(|r| is_tracked(r)), after.iter().any(|r| is_tracked(r))) {
    (false, true) => {
      Some(if before_complete { Change::TrackingEvidenceAdded } else { Change::Unknown })
    }
    (true, false) => {
      Some(if after_complete { Change::TrackingEvidenceRemoved } else { Change::Unknown })
    }
    _ => Some(Change::EvidenceChanged),
  }
}

type GuardKey<'a> = (PathKey<'a>, u8);
type EvidenceKey<'a> = (ScopeTrackReason, BTreeSet<GuardKey<'a>>);

/// Compare facts without byte offsets or wording; moving lines is not a dependency change.
fn evidence_key<'a>(reads: &[&'a ScopeExplainDep]) -> BTreeSet<EvidenceKey<'a>> {
  reads
    .iter()
    .map(|read| {
      let guards = read
        .guard_evidence
        .iter()
        .map(|g| ((g.binding.as_str(), g.property.as_deref()), g.role as u8))
        .collect();
      (read.reason, guards)
    })
    .collect()
}

impl ScopeDiff<'_> {
  pub fn render_json(&self) -> Result<String, serde_json::Error> {
    let changes = self
      .changes
      .iter()
      .map(|change| {
        serde_json::json!({
          "binding": change.binding,
          "property": change.property,
          "change": change.change.code(),
          "before": change.before,
          "after": change.after,
        })
      })
      .collect::<Vec<_>>();
    serde_json::to_string_pretty(&serde_json::json!({
      "schema_version": 1,
      "module_id": self.module_id,
      "kind": self.kind,
      "binding": self.binding,
      "before": self.before,
      "after": self.after,
      "unpaired_offset_paths": self.unpaired_offset_paths,
      "changes": changes,
    }))
  }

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
          for guard in &read.guard_evidence {
            let property =
              guard.property.as_ref().map_or_else(String::new, |name| format!(".{name}"));
            let _write = write!(
              text,
              "; guard {}{property} at {}:{}",
              guard.binding, guard.span.line, guard.span.column
            );
          }
          text.push('\n');
        }
      }
    }
    text
  }
}
