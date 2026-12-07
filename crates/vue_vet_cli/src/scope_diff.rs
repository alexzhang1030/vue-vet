//! Compare the existing static evidence for one named scope in two checkouts.
use std::fmt::Write;

use serde::{Serialize, Serializer, ser::SerializeSeq};

use vue_vet_core::{ReactiveGuardRole, ScopeExplain, ScopeExplainDep, SourceSpan};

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
  #[serde(skip_serializing_if = "Option::is_none")]
  imported_helper: Option<Box<HelperChange<'a>>>,
}

#[derive(Serialize)]
struct HelperChange<'a> {
  caller_module_id: &'a str,
  definition_module_id: &'a str,
  export: &'a str,
  before_local: &'a str,
  after_local: &'a str,
  before_call: SourceSpan,
  after_call: SourceSpan,
  before_definition: SourceSpan,
  after_definition: SourceSpan,
  #[serde(skip_serializing_if = "Option::is_none")]
  argument: Option<HelperArgument<'a>>,
  changes: Vec<PathChange<'a>>,
  uncompared_predicates: Vec<&'a str>,
}

#[derive(Serialize)]
struct HelperArgument<'a> {
  caller_binding: &'a str,
  before: ArgumentSite<'a>,
  after: ArgumentSite<'a>,
}

#[derive(Serialize)]
struct ArgumentSite<'a> {
  caller_declaration: SourceSpan,
  caller_use: SourceSpan,
  parameter_name: &'a str,
  parameter: SourceSpan,
}

struct ReadList<'a>([&'a [ScopeExplainDep]; 2]);

impl ReadList<'_> {
  fn is_empty(&self) -> bool {
    self.0.iter().all(|group| group.is_empty())
  }
}

impl Serialize for ReadList<'_> {
  fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
    let [tracked, outside] = self.0;
    let mut sequence = serializer.serialize_seq(Some(tracked.len() + outside.len()))?;
    for read in tracked.iter().chain(outside) {
      sequence.serialize_element(read)?;
    }
    sequence.end()
  }
}
type ConditionIndex<'a> = &'a [(usize, String)];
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
pub enum Change {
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
pub struct PathChange<'a> {
  binding: &'a str,
  property: Option<&'a str>,
  pub change: Change,
  before: ReadList<'a>,
  after: ReadList<'a>,
  #[serde(skip_serializing_if = "Option::is_none")]
  before_condition: Option<&'a str>,
  #[serde(skip_serializing_if = "Option::is_none")]
  after_condition: Option<&'a str>,
}

// The opt-in compare path is not part of a normal scan.
#[cold]
pub fn compare<'a>(
  before: &'a [ScopeExplain],
  after: &'a [ScopeExplain],
  conditions: [ConditionIndex<'a>; 2],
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

  let evidence = compare_evidence(before, after, conditions);
  Ok(ScopeDiff {
    schema_version: 2,
    module_id: &after.module_id,
    kind: &after.kind,
    binding,
    before,
    after,
    unpaired_offset_paths: evidence.unpaired,
    changes: evidence.changes,
    uncompared_predicates: evidence.unknown_predicates,
    imported_helper: None,
  })
}

pub struct ComparedEvidence<'a> {
  pub changes: Vec<PathChange<'a>>,
  pub unknown_predicates: Vec<&'a str>,
  pub unpaired: bool,
}

#[cold]
pub fn compare_evidence<'a>(
  before: &'a ScopeExplain,
  after: &'a ScopeExplain,
  conditions: [ConditionIndex<'a>; 2],
) -> ComparedEvidence<'a> {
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
    let [old_condition, new_condition] = paired_conditions([old_tracks, new_tracks], conditions);
    let (change, predicate_unknown) = change_for(
      old,
      new,
      before.analysis_complete && !before_unpaired,
      after.analysis_complete && !after_unpaired,
      [old_condition, new_condition],
    );
    if predicate_unknown {
      uncompared_predicates.push(path);
    }
    if let Some(change) = change {
      changes.push(PathChange {
        binding: &first.binding,
        property: first.property.as_deref(),
        change,
        before: ReadList(old),
        after: ReadList(new),
        before_condition: old_condition,
        after_condition: new_condition,
      });
    }
  }
  ComparedEvidence {
    changes,
    unknown_predicates: uncompared_predicates,
    unpaired: before_unpaired || after_unpaired,
  }
}

fn change_for(
  before: [&[ScopeExplainDep]; 2],
  after: [&[ScopeExplainDep]; 2],
  before_complete: bool,
  after_complete: bool,
  conditions: [Option<&str>; 2],
) -> (Option<Change>, bool) {
  if includes_evidence(before, after) && includes_evidence(after, before) {
    let [old, new] = conditions;
    if let Some((old, new)) = old.zip(new) {
      return ((old != new).then_some(Change::EvidenceChanged), false);
    }
    let guarded = before[0].iter().chain(after[0]).any(|read| {
      read.guard_evidence.iter().any(|guard| guard.role == ReactiveGuardRole::BranchTest)
    });
    return (None, guarded);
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

fn paired_conditions<'a>(
  reads: [&[ScopeExplainDep]; 2],
  indexes: [ConditionIndex<'a>; 2],
) -> [Option<&'a str>; 2] {
  let mut result = [None; 2];
  for ((out, reads), index) in result.iter_mut().zip(reads).zip(indexes) {
    if let [read] = reads {
      *out = index
        .iter()
        .find(|(offset, _)| *offset == read.span.offset)
        .map(|(_, value)| value.as_str());
    }
  }
  result
}

impl<'a> ScopeDiff<'a> {
  #[cold]
  pub fn attach_helper(
    &mut self,
    before: &'a vue_vet_reactivity::ScopedHelper,
    after: &'a vue_vet_reactivity::ScopedHelper,
  ) {
    if before.scope.module_id != after.scope.module_id
      || before.call.exported != after.call.exported
    {
      return;
    }
    let argument = match (before.call.argument.as_deref(), after.call.argument.as_deref()) {
      (None, None) => None,
      (Some(a), Some(b)) if a.binding == b.binding => {
        let (Some(old), Some(new)) = (&before.parameter, &after.parameter) else { return };
        Some(HelperArgument {
          caller_binding: &a.binding,
          before: ArgumentSite {
            caller_declaration: a.declaration,
            caller_use: a.usage,
            parameter_name: &old.name,
            parameter: old.span,
          },
          after: ArgumentSite {
            caller_declaration: b.declaration,
            caller_use: b.usage,
            parameter_name: &new.name,
            parameter: new.span,
          },
        })
      }
      _ => return,
    };
    let Ok(diff) = compare(
      std::slice::from_ref(&before.scope),
      std::slice::from_ref(&after.scope),
      [&before.conditions, &after.conditions],
    ) else {
      return;
    };
    if diff.changes.is_empty() && diff.uncompared_predicates.is_empty() {
      return;
    }
    self.imported_helper = Some(Box::new(HelperChange {
      caller_module_id: self.module_id,
      definition_module_id: &after.scope.module_id,
      export: &after.call.exported,
      before_local: &before.call.local,
      after_local: &after.call.local,
      before_call: before.call.span,
      after_call: after.call.span,
      before_definition: before.scope.span,
      after_definition: after.scope.span,
      argument,
      changes: diff.changes,
      uncompared_predicates: diff.uncompared_predicates,
    }));
  }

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
    render_paths(&mut text, &self.changes, &self.uncompared_predicates);
    if self.changes.is_empty() && self.imported_helper.is_none() {
      text.push_str("No difference in comparable static evidence.\n");
    }
    if let Some(helper) = &self.imported_helper {
      let _write = writeln!(
        text,
        "bounded comparison via direct import {}:{}",
        helper.definition_module_id, helper.export
      );
      let argument_name = helper.argument.as_ref().map_or("", |arg| arg.caller_binding);
      for (side, local, call, def) in [
        ("before", helper.before_local, helper.before_call, helper.before_definition),
        ("after", helper.after_local, helper.after_call, helper.after_definition),
      ] {
        let _write = writeln!(
          text,
          "  {side}: {local}({argument_name}) at {}:{}:{}; definition at {}:{}:{}",
          helper.caller_module_id,
          call.line,
          call.column,
          helper.definition_module_id,
          def.line,
          def.column
        );
      }
      if let Some(argument) = &helper.argument {
        for (side, origin) in [("before", &argument.before), ("after", &argument.after)] {
          let _write = writeln!(
            text,
            "  {side}: argument {} at {}:{}:{} binds to {} at {}:{}:{}",
            argument.caller_binding,
            helper.caller_module_id,
            origin.caller_use.line,
            origin.caller_use.column,
            origin.parameter_name,
            helper.definition_module_id,
            origin.parameter.line,
            origin.parameter.column
          );
        }
      }
      render_paths(&mut text, &helper.changes, &helper.uncompared_predicates);
    }
    text
  }
}

#[cold]
fn render_paths(text: &mut String, changes: &[PathChange<'_>], uncompared: &[&str]) {
  for path in uncompared {
    let _write = writeln!(text, "{path}: predicate comparison unknown (unsupported or ambiguous)");
  }
  for change in changes {
    let property = change.property.map_or_else(String::new, |name| format!(".{name}"));
    let _write = writeln!(text, "{}{property}: {}", change.binding, change.change.label());
    for (label, reads, condition) in [
      ("before", &change.before, change.before_condition),
      ("after", &change.after, change.after_condition),
    ] {
      if reads.is_empty() {
        let _write = writeln!(text, "  {label}: no modeled read");
      }
      for read in reads.0.into_iter().flatten() {
        let _write =
          write!(text, "  {label} {}:{} — {}", read.span.line, read.span.column, read.reason_label);
        for guard in &read.guard_evidence {
          let property =
            guard.property.as_ref().map_or_else(String::new, |name| format!(".{name}"));
          let _write = write!(
            text,
            "; guard {}{property} at {}:{}",
            guard.binding, guard.span.line, guard.span.column
          );
        }
        if let Some(condition) = condition {
          let _write = write!(text, "; branch {condition}");
        }
        text.push('\n');
      }
    }
  }
}
