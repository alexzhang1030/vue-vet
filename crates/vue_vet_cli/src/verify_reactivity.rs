//! Compare bounded static tracking evidence for one base/head patch.
use std::{path::Path, process::ExitCode, sync::Arc};

use serde::Serialize;
use vue_vet_core::{ReactiveGuardRole, ScopeExplain, SourceSpan, TrackingScopeFact};
use vue_vet_project::EdgeKind;
use vue_vet_reactivity::{ScopedHelper, explain_tracking_scope};
use vue_vet_session::{AnalysisSnapshot, ProjectSession, RuleGroupId};

use crate::{
  Cli, OutputFormat, open_session_at,
  report::operational_failure,
  scope_diff::{Change, PathChange, compare_evidence},
};

const MAX_FILES: usize = 64;
const MAX_SCOPES: usize = 128;
const MAX_READS: usize = 512;
const MAX_LINKS: usize = 256;
const MAX_PROBLEMS: usize = 256;
type InputRows = Vec<(String, Arc<[u8]>)>;
type ScopeKey<'a> = (&'a str, &'a str, u8, &'a str);

#[derive(Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
  Unknown,
  Changed,
  UnchangedWithinModel,
}

#[derive(Serialize)]
struct Report<'a> {
  schema_version: u8,
  status: Status,
  model_complete: bool,
  truncated: bool,
  limits: Limits,
  problems: Vec<Problem<'a>>,
  scopes: Vec<ScopeRow<'a>>,
}

#[derive(Serialize)]
struct Limits {
  affected_files: usize,
  scopes: usize,
  reads_per_scope: usize,
}

#[derive(Eq, PartialEq, Serialize)]
struct Problem<'a> {
  file: &'a str,
  reason: &'static str,
}

#[derive(Serialize)]
struct EvidenceSource<'a> {
  module_id: &'a str,
  span: SourceSpan,
  call_span: Option<SourceSpan>,
}

#[derive(Serialize)]
struct ScopeRow<'a> {
  module_id: &'a str,
  binding: &'a str,
  callee: &'a str,
  status: Status,
  reason: &'static str,
  #[serde(skip_serializing_if = "Option::is_none")]
  kind: Option<&'a str>,
  #[serde(skip_serializing_if = "Option::is_none")]
  before_source: Option<EvidenceSource<'a>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  after_source: Option<EvidenceSource<'a>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  changes: Option<Vec<PathChange<'a>>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  uncompared_predicates: Option<Vec<&'a str>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  before_unknown_calls: Option<&'a [String]>,
  #[serde(skip_serializing_if = "Option::is_none")]
  after_unknown_calls: Option<&'a [String]>,
}

impl<'a> ScopeRow<'a> {
  const fn unknown((module_id, binding, _, callee): ScopeKey<'a>, reason: &'static str) -> Self {
    Self {
      module_id,
      binding,
      callee,
      reason,
      status: Status::Unknown,
      kind: None,
      before_source: None,
      after_source: None,
      changes: None,
      uncompared_predicates: None,
      before_unknown_calls: None,
      after_unknown_calls: None,
    }
  }
}

type ScopedProjection = (Vec<(usize, String)>, Option<ScopedHelper>);

struct PreparedProof {
  callers: [ScopeExplain; 2],
  projections: [ScopedProjection; 2],
}

struct Checkout {
  session: ProjectSession,
  snapshot: AnalysisSnapshot,
  inputs: InputRows,
  truncated: bool,
}

fn checkout(cli: &Cli, path: &Path, groups: &[RuleGroupId]) -> Result<Checkout, String> {
  let (session, mut progress) = open_session_at(cli, path, groups)?;
  let result = session.analyze();
  progress.stop();
  let snapshot = result.map_err(|error| error.to_string())?;
  let (inputs, truncated) = session.verification_inventory().map_err(|error| error.to_string())?;
  Ok(Checkout { session, snapshot, inputs, truncated })
}

#[cold]
#[expect(clippy::print_stdout, reason = "verification is an early-exit JSON CLI surface")]
pub fn run(cli: &Cli, base: &Path, groups: &[RuleGroupId]) -> ExitCode {
  if !matches!(cli.format, OutputFormat::Json | OutputFormat::Text) || cli.fix.mode().is_some() {
    return operational_failure(cli, "patch verification emits JSON and does not apply fixes");
  }
  if !base.is_dir() || !cli.path.is_dir() {
    return operational_failure(cli, "patch verification requires two checkout directories");
  }
  let result =
    (|| Ok::<_, String>([checkout(cli, base, groups)?, checkout(cli, &cli.path, groups)?]))();
  let sides = match result {
    Ok(sides) => sides,
    Err(error) => return operational_failure(cli, &error),
  };
  let (output, status) = verify(&sides);
  match output {
    Ok(output) => {
      println!("{output}");
      ExitCode::from(status)
    }
    Err(error) => operational_failure(cli, &error.to_string()),
  }
}

fn source_file(module: &str) -> &str {
  module.strip_suffix("#script").unwrap_or(module)
}

fn source_path(path: &str) -> bool {
  matches!(
    Path::new(path).extension().and_then(|extension| extension.to_str()),
    Some("vue" | "js" | "jsx" | "ts" | "tsx" | "mts" | "cts" | "mjs" | "cjs")
  )
}

fn changed_inputs(sides: &[Checkout; 2]) -> Vec<&str> {
  let [mut left, mut right] = sides.each_ref().map(|side| side.inputs.as_slice());
  let mut changed = Vec::new();
  while let (Some(((a, old_bytes), old_rest)), Some(((b, new_bytes), new_rest))) =
    (left.split_first(), right.split_first())
  {
    match a.cmp(b) {
      std::cmp::Ordering::Less => {
        changed.push(a.as_str());
        left = old_rest;
      }
      std::cmp::Ordering::Greater => {
        changed.push(b.as_str());
        right = new_rest;
      }
      std::cmp::Ordering::Equal => {
        if old_bytes != new_bytes {
          changed.push(a.as_str());
        }
        (left, right) = (old_rest, new_rest);
      }
    }
  }
  changed.extend(left.iter().chain(right).map(|(name, _)| name.as_str()));
  changed
}

fn file_edges(side: &Checkout) -> impl Iterator<Item = (&str, &str, EdgeKind)> {
  side.snapshot.graph.edges.iter().filter_map(|edge| {
    let from = edge.from.strip_prefix("file:")?;
    let to = edge.to.strip_prefix("file:")?;
    (from != to).then_some((from, to, edge.kind))
  })
}

struct Candidate<'a> {
  key: ScopeKey<'a>,
  before: Option<&'a TrackingScopeFact>,
  after: Option<&'a TrackingScopeFact>,
  ambiguous: bool,
}

#[inline(never)]
fn prepare_pair(
  sides: &[Checkout; 2],
  candidate: &Candidate<'_>,
) -> Result<PreparedProof, &'static str> {
  let (Some(before), Some(after), false) = (candidate.before, candidate.after, candidate.ambiguous)
  else {
    return Err("missing_or_ambiguous_counterpart");
  };
  let key = candidate.key;
  if [before, after].iter().any(|scope| scope.reads.len() > MAX_READS) {
    return Err("per_scope_read_limit");
  }
  let callers = [explain_tracking_scope(key.0, before), explain_tracking_scope(key.0, after)];
  let [base, head] = sides;
  let [before, after] = &callers;
  let projections = [
    base.session.scoped_evidence(std::slice::from_ref(before)),
    head.session.scoped_evidence(std::slice::from_ref(after)),
  ];
  Ok(PreparedProof { callers, projections })
}

#[inline(never)]
fn assess_scope<'a>(
  key: ScopeKey<'a>,
  proof: &'a Result<PreparedProof, &'static str>,
  consumed: &mut Vec<(usize, &'a str, &'a str)>,
) -> ScopeRow<'a> {
  let proof = match proof {
    Ok(proof) => proof,
    Err(reason) => return ScopeRow::unknown(key, reason),
  };
  let PreparedProof { callers, projections } = proof;
  let helpers = projections.each_ref().map(|(_, helper)| helper.as_ref());
  if !compatible_helpers(helpers, callers) {
    return ScopeRow::unknown(key, "unpaired_helper_identity");
  }
  let effective = [
    helpers[0].map_or(&callers[0], |helper| &helper.scope),
    helpers[1].map_or(&callers[1], |helper| &helper.scope),
  ];
  if effective.iter().any(|scope| scope.tracks.len() + scope.does_not_track.len() > MAX_READS) {
    return ScopeRow::unknown(key, "per_scope_read_limit");
  }
  let source = |scope: &'a ScopeExplain, helper: Option<&ScopedHelper>| EvidenceSource {
    module_id: &scope.module_id,
    span: scope.span,
    call_span: helper.map(|helper| helper.call.span),
  };
  let mut row = ScopeRow::unknown(key, "incomplete_scope");
  row.kind = Some(&callers[1].kind);
  row.before_source = Some(source(effective[0], helpers[0]));
  row.after_source = Some(source(effective[1], helpers[1]));
  if effective.iter().any(|scope| !scope.analysis_complete) {
    row.before_unknown_calls = Some(&effective[0].unknown_calls);
    row.after_unknown_calls = Some(&effective[1].unknown_calls);
    return row;
  }
  for (index, helper) in helpers.into_iter().enumerate() {
    if let Some(helper) = helper {
      consumed.push((index, source_file(key.0), source_file(&helper.scope.module_id)));
    }
  }
  let conditions = [
    helpers[0].map_or(projections[0].0.as_slice(), |helper| helper.conditions.as_slice()),
    helpers[1].map_or(projections[1].0.as_slice(), |helper| helper.conditions.as_slice()),
  ];
  let evidence = compare_evidence(effective[0], effective[1], conditions);
  (row.status, row.reason) = if evidence.unpaired
    || !evidence.unknown_predicates.is_empty()
    || effective.iter().any(|scope| {
      scope.tracks.iter().any(|read| {
        read.guard_evidence.iter().any(|guard| guard.role != ReactiveGuardRole::BranchTest)
      })
    })
    || evidence.changes.iter().any(|change| matches!(change.change, Change::Unknown))
  {
    (Status::Unknown, "unpaired_or_unsupported_evidence")
  } else if evidence.changes.is_empty() {
    (Status::UnchangedWithinModel, "comparable_tracking_evidence_matches")
  } else {
    (Status::Changed, "comparable_tracking_evidence_changed")
  };
  row.changes = Some(evidence.changes);
  row.uncompared_predicates = Some(evidence.unknown_predicates);
  row
}

fn compatible_helpers(helpers: [Option<&ScopedHelper>; 2], callers: &[ScopeExplain; 2]) -> bool {
  match helpers {
    [None, None] => true,
    [Some(helper), None] => matches_argument(helper, &callers[1]),
    [None, Some(helper)] => matches_argument(helper, &callers[0]),
    [Some(left), Some(right)] => {
      left.scope.module_id == right.scope.module_id
        && left.call.exported == right.call.exported
        && left.call.argument.as_ref().map(|argument| argument.binding.as_str())
          == right.call.argument.as_ref().map(|argument| argument.binding.as_str())
    }
  }
}

fn matches_argument(helper: &ScopedHelper, inline: &ScopeExplain) -> bool {
  helper.call.argument.as_ref().is_some_and(|argument| {
    inline.tracks.iter().chain(&inline.does_not_track).all(|read| read.binding == argument.binding)
  })
}

type ImportLink<'a> = (usize, &'a str, &'a str);

struct Plan<'a> {
  changed: Vec<&'a str>,
  affected: Vec<&'a str>,
  links: Vec<ImportLink<'a>>,
  candidates: Vec<Candidate<'a>>,
  problems: Vec<Problem<'a>>,
  truncated: bool,
}

impl<'a> Plan<'a> {
  fn note(&mut self, file: &'a str, reason: &'static str) {
    let problem = Problem { file, reason };
    if !self.problems.contains(&problem) {
      if self.problems.len() >= MAX_PROBLEMS {
        self.truncated = true;
      } else {
        self.problems.push(problem);
      }
    }
  }

  fn cut(&mut self, reason: &'static str) {
    self.truncated = true;
    self.note("", reason);
  }
}

#[cold]
#[inline(never)]
fn plan(sides: &[Checkout; 2]) -> Plan<'_> {
  let mut plan = Plan {
    changed: Vec::new(),
    affected: Vec::new(),
    links: Vec::new(),
    candidates: Vec::new(),
    problems: Vec::new(),
    truncated: false,
  };
  if sides.iter().any(|side| side.truncated) {
    plan.cut("inventory_truncated");
    return plan;
  }
  for input in changed_inputs(sides) {
    if source_path(input) {
      if plan.changed.len() == MAX_FILES {
        plan.cut("affected_file_limit");
        return plan;
      }
      plan.changed.push(input);
    } else {
      plan.note(input, "analysis_context_changed");
    }
  }
  plan.affected.clone_from(&plan.changed);
  for (index, side) in sides.iter().enumerate() {
    for (from, to, kind) in file_edges(side) {
      if plan.changed.contains(&to) && matches!(kind, EdgeKind::Import) {
        if !plan.affected.contains(&from) {
          if plan.affected.len() == MAX_FILES {
            plan.cut("affected_file_limit");
            return plan;
          }
          plan.affected.push(from);
        }
        if !plan.links.contains(&(index, from, to)) {
          if plan.links.len() == MAX_LINKS {
            plan.cut("direct_link_limit");
            return plan;
          }
          plan.links.push((index, from, to));
        }
      }
    }
  }
  inspect_coverage(sides, &mut plan);
  collect_candidates(sides, &mut plan);
  plan
}

#[cold]
#[inline(never)]
fn inspect_coverage<'a>(sides: &'a [Checkout; 2], plan: &mut Plan<'a>) {
  for (index, side) in sides.iter().enumerate() {
    for (from, to, kind) in file_edges(side) {
      if (plan.affected.contains(&to) && !plan.affected.contains(&from))
        || (plan.changed.contains(&to)
          && !matches!(kind, EdgeKind::Import)
          && !plan.links.contains(&(index, from, to)))
      {
        plan.note(from, "unsupported_or_downstream_dependency");
      }
    }
    for index in 0..plan.changed.len() {
      let Some(&file) = plan.changed.get(index) else { continue };
      let exists = side.inputs.binary_search_by(|(name, _)| name.as_str().cmp(file)).is_ok();
      if exists
        && (!side.snapshot.analyzed_files.iter().any(|source| source == file)
          || !side
            .snapshot
            .graph
            .module_reactivity
            .iter()
            .any(|module| source_file(module.id.as_str()) == file))
      {
        plan.note(file, "changed_file_not_modeled");
      }
    }
    for issue in side.snapshot.issues.iter() {
      if let Some(file) = &issue.file
        && plan.affected.contains(&file.as_str())
      {
        plan.note(file.as_str(), "affected_file_analysis_failed");
      }
    }
  }
}

#[cold]
#[inline(never)]
fn collect_candidates<'a>(sides: &'a [Checkout; 2], plan: &mut Plan<'a>) {
  for (index, side) in sides.iter().enumerate() {
    for module in side.snapshot.graph.module_reactivity.iter() {
      let id = module.id.as_str();
      let source = source_file(id);
      if !plan.affected.contains(&source) {
        continue;
      }
      for fact in &module.graph.scopes {
        let Some(binding) = fact.binding.as_deref() else {
          plan.note(source, "anonymous_scope");
          continue;
        };
        let key = (id, binding, fact.kind as u8, fact.callee.as_str());
        if let Some(entry) = plan.candidates.iter_mut().find(|entry| entry.key == key) {
          let target = if index == 0 { &mut entry.before } else { &mut entry.after };
          entry.ambiguous |= target.replace(fact).is_some();
        } else {
          if plan.candidates.len() == MAX_SCOPES {
            plan.cut("affected_scope_limit");
            return;
          }
          let (before, after) = if index == 0 { (Some(fact), None) } else { (None, Some(fact)) };
          plan.candidates.push(Candidate { key, before, after, ambiguous: false });
        }
      }
    }
  }
}

#[cold]
fn verify(sides: &[Checkout; 2]) -> (Result<String, serde_json::Error>, u8) {
  let mut plan = plan(sides);
  let prepared;
  let mut rows = Vec::new();
  let mut changed = false;
  let mut unknown = false;
  if !plan.truncated {
    prepared = plan
      .candidates
      .iter()
      .map(|candidate| (candidate.key, prepare_pair(sides, candidate)))
      .collect::<Vec<_>>();
    let mut consumed = Vec::new();
    for (key, proof) in &prepared {
      let row = assess_scope(*key, proof, &mut consumed);
      changed |= row.status == Status::Changed;
      unknown |= row.status == Status::Unknown;
      plan.truncated |= row.reason == "per_scope_read_limit";
      rows.push(row);
    }
    for index in 0..plan.links.len() {
      let Some(&(side, from, to)) = plan.links.get(index) else { continue };
      if !consumed.contains(&(side, from, to)) {
        plan.note(from, "direct_import_effect_unproven");
      }
    }
    for index in 0..plan.changed.len() {
      let Some(&file) = plan.changed.get(index) else { continue };
      if !plan.candidates.iter().any(|entry| source_file(entry.key.0) == file)
        && !consumed.iter().any(|(_, _, definition)| *definition == file)
      {
        plan.note(file, "changed_file_without_compared_scope");
      }
    }
  }
  if rows.is_empty() && plan.problems.is_empty() {
    plan.note("", "no_comparable_affected_scope");
  }
  let (status, exit) = if changed {
    (Status::Changed, 1)
  } else if unknown || !plan.problems.is_empty() {
    (Status::Unknown, 2)
  } else {
    (Status::UnchangedWithinModel, 0)
  };
  let report = Report {
    schema_version: 1,
    status,
    model_complete: !unknown && plan.problems.is_empty() && !plan.truncated,
    truncated: plan.truncated,
    limits: Limits { affected_files: MAX_FILES, scopes: MAX_SCOPES, reads_per_scope: MAX_READS },
    problems: plan.problems,
    scopes: rows,
  };
  (serde_json::to_string_pretty(&report), exit)
}
