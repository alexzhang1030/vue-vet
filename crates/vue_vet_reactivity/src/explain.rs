//! Static tracking-scope explanation — “would Vue re-run this?”
//!
//! Pure consumers of [`ReactivityGraph`] / [`TrackingScopeFact`]. No Oxc, no I/O.

use std::cmp::Ordering;

use vue_vet_core::{
  ReactiveReadKind, ReactivityGraph, ScopeExplain, ScopeExplainDep, ScopeTrackReason,
  TrackingScopeFact, TrackingScopeKind,
};

/// Build a multi-consumer explain payload for one tracking scope.
#[must_use]
pub fn explain_tracking_scope(module_id: &str, scope: &TrackingScopeFact) -> ScopeExplain {
  let reads = &scope.reads;
  let mut paths = reads.iter().map(read_path).collect::<Vec<_>>();
  let order = stable_order(reads.len(), &|i, j| {
    let key = |i: usize| {
      let (path, read) = paths.get(i).zip(reads.get(i))?;
      Some((path.as_str(), track_reason(read.kind), read.span.offset))
    };
    key(i).cmp(&key(j))
  });

  let mut tracks = Vec::new();
  let mut does_not_track = Vec::new();
  for index in order {
    let Some((read, path)) = reads.get(index).zip(paths.get_mut(index)) else { continue };
    let dep = dep_from_read(read, std::mem::take(path));
    match read.kind {
      ReactiveReadKind::Unconditional | ReactiveReadKind::Conditional => tracks.push(dep),
      ReactiveReadKind::AfterAwait | ReactiveReadKind::OutsideTracking => {
        does_not_track.push(dep);
      }
    }
  }

  let mut uncertain = scope.uncertain_accesses.clone();
  uncertain.sort();
  uncertain.dedup();
  let mut unknown_calls = scope.unknown_calls.clone();
  unknown_calls.sort();
  unknown_calls.dedup();
  let follow_truncated = scope.follow_truncated;
  let analysis_complete = scope.coverage_complete();

  let summary = scope_summary(scope, &tracks, &does_not_track, &uncertain);
  ScopeExplain {
    module_id: module_id.into(),
    kind: scope_kind_label(scope.kind).into(),
    callee: scope.callee.clone(),
    binding: scope.binding.clone(),
    span: scope.span,
    summary,
    tracks,
    does_not_track,
    uncertain,
    unknown_calls,
    evaluation_gaps: scope.evaluation_gaps.clone(),
    follow_truncated,
    analysis_complete,
  }
}

/// Sort small references by the explain result's stable order before
/// materializing the substantially larger, owned result DTOs.
#[must_use]
#[cold]
pub fn explain_tracking_scopes_ordered(
  matches: &[(&str, &TrackingScopeFact)],
) -> Vec<ScopeExplain> {
  let key = |index: usize| {
    let (module, scope) = matches.get(index)?;
    Some((*module, scope.span.offset, scope_kind_label(scope.kind), scope.callee.as_str()))
  };
  stable_order(matches.len(), &|i, j| key(i).cmp(&key(j)))
    .into_iter()
    .filter_map(|index| {
      let (module, scope) = matches.get(index)?;
      Some(explain_tracking_scope(module, scope))
    })
    .collect()
}

/// Select scopes in a graph matching a human query.
///
/// Supported forms (case-sensitive for names):
/// - `binding` — `scope.binding == query`
/// - `module:binding` — module id ends with / equals left, binding matches right
/// - `module@offset` or `@offset` — span **start** equals offset; if none, the
///   tightest scope **covering** that byte (same rule as [`scope_covering_span`])
/// - `callee@offset` — callee + span start (exact; no covering fallback)
#[must_use]
pub fn select_tracking_scopes<'graph>(
  module_id: &str,
  graph: &'graph ReactivityGraph,
  query: &str,
) -> Vec<&'graph TrackingScopeFact> {
  let query = query.trim();
  if query.is_empty() {
    return Vec::new();
  }

  if let Some(offset) = parse_bare_at_offset(query) {
    return scopes_at_offset(graph, offset);
  }
  if let Some((left, right)) = query.split_once(':')
    && module_id_matches(module_id, left)
    && let Some(offset) = parse_bare_at_offset(right)
  {
    return scopes_at_offset(graph, offset);
  }

  let mut selected = Vec::new();
  for scope in &graph.scopes {
    if scope_matches(module_id, scope, query) {
      selected.push(scope);
    }
  }
  selected
}

/// `@42` — a point query. `callee@42` stays exact-start via [`scope_matches`].
fn parse_bare_at_offset(query: &str) -> Option<usize> {
  query.strip_prefix('@')?.parse().ok()
}

fn scopes_at_offset(graph: &ReactivityGraph, offset: usize) -> Vec<&TrackingScopeFact> {
  let exact = graph.scopes.iter().filter(|scope| scope.span.offset == offset).collect::<Vec<_>>();
  if !exact.is_empty() {
    return exact;
  }
  // Length 1 so the caret must sit on a byte inside the span, not on the exclusive end.
  scope_covering_span(graph, offset, 1).into_iter().collect()
}

/// Find the tightest tracking scope covering a diagnostic span (same module).
#[must_use]
pub fn scope_covering_span(
  graph: &ReactivityGraph,
  offset: usize,
  length: usize,
) -> Option<&TrackingScopeFact> {
  let end = offset.saturating_add(length);
  graph
    .scopes
    .iter()
    .filter(|scope| {
      let scope_end = scope.span.offset.saturating_add(scope.span.length);
      scope.span.offset <= offset && end <= scope_end
    })
    .min_by_key(|scope| (scope.span.length, scope.span.offset))
}

/// Both consumers sort only indices, sharing one sort implementation and retaining
/// the original order for equal keys.
#[inline(never)]
fn stable_order(len: usize, compare: &dyn Fn(usize, usize) -> Ordering) -> Vec<usize> {
  let mut indices = (0..len).collect::<Vec<_>>();
  indices.sort_by(|&left, &right| compare(left, right));
  indices
}

/// Module prefix when the query names a file (`App.vue:label`, `App.vue:@20`,
/// `App.vue:`). Bare `@offset`, `callee@offset`, and binding names stay
/// workspace-wide.
#[must_use]
pub fn query_module_prefix(query: &str) -> Option<&str> {
  let query = query.trim();
  let (prefix, _) = query.split_once(':')?;
  if prefix.is_empty() {
    return None;
  }
  Some(prefix)
}

/// True when `module_id` equals or ends with `query_module` (path suffix).
#[must_use]
pub fn module_id_matches(module_id: &str, query_module: &str) -> bool {
  module_id == query_module
    || module_id.ends_with(query_module)
    || module_id.ends_with(&format!("/{query_module}"))
    || PathTail(module_id).ends_with(query_module)
}

fn scope_matches(module_id: &str, scope: &TrackingScopeFact, query: &str) -> bool {
  if let Some((left, right)) = query.split_once(':') {
    return module_id_matches(module_id, left) && scope_matches(module_id, scope, right);
  }
  if let Some(offset_text) = query.strip_prefix('@') {
    return offset_text.parse::<usize>().ok() == Some(scope.span.offset);
  }
  if let Some((left, right)) = query.split_once('@')
    && let Ok(offset) = right.parse::<usize>()
  {
    let left_ok = scope.callee == left
      || scope.binding.as_deref() == Some(left)
      || module_id_matches(module_id, left);
    return left_ok && scope.span.offset == offset;
  }
  scope.binding.as_deref() == Some(query)
    || scope.callee == query
    || format!("{}({})", scope_kind_label(scope.kind), scope.callee) == query
}

/// Tiny helper so we do not pull `Path` into every call for suffix checks.
struct PathTail<'a>(&'a str);
impl PathTail<'_> {
  fn ends_with(&self, suffix: &str) -> bool {
    self.0 == suffix
      || self.0.ends_with(&format!("/{suffix}"))
      || self.0.ends_with(&format!("\\{suffix}"))
  }
}

fn read_path(read: &vue_vet_core::ReactiveReadFact) -> String {
  match read.property.as_deref() {
    Some(property) if !property.is_empty() => format!("{}.{}", read.binding, property),
    _ => read.binding.clone(),
  }
}

const fn track_reason(kind: ReactiveReadKind) -> ScopeTrackReason {
  match kind {
    ReactiveReadKind::Unconditional => ScopeTrackReason::Unconditional,
    ReactiveReadKind::Conditional => ScopeTrackReason::Conditional,
    ReactiveReadKind::AfterAwait => ScopeTrackReason::AfterAwait,
    ReactiveReadKind::OutsideTracking => ScopeTrackReason::OutsideTracking,
  }
}

fn dep_from_read(read: &vue_vet_core::ReactiveReadFact, path: String) -> ScopeExplainDep {
  let reason_label = match read.kind {
    ReactiveReadKind::Unconditional => "synchronous read with no inferred control-flow guard",
    ReactiveReadKind::Conditional if read.guards.is_empty() => {
      "synchronous read behind a control-flow guard; no reactive guard identified"
    }
    ReactiveReadKind::Conditional => "synchronous read behind a control-flow guard",
    ReactiveReadKind::AfterAwait => "not tracked (after await)",
    ReactiveReadKind::OutsideTracking => {
      "not tracked (outside active tracking: then/nextTick/callback)"
    }
  };
  let mut guards = read
    .guards
    .iter()
    .map(|guard| {
      guard
        .property
        .as_deref()
        .map_or_else(|| guard.binding.clone(), |property| format!("{}.{}", guard.binding, property))
    })
    .collect::<Vec<_>>();
  guards.sort();
  guards.dedup();
  ScopeExplainDep {
    binding: read.binding.clone(),
    property: read.property.clone(),
    path,
    reason: track_reason(read.kind),
    reason_label: reason_label.into(),
    span: read.span,
    guards,
    guard_evidence: read.guards.clone(),
  }
}

fn scope_summary(
  scope: &TrackingScopeFact,
  tracks: &[ScopeExplainDep],
  does_not_track: &[ScopeExplainDep],
  uncertain: &[String],
) -> String {
  let who = scope.binding.as_deref().map_or_else(|| scope.callee.as_str(), |name| name);
  if !scope.coverage_complete() {
    let mut bits = Vec::new();
    if !scope.unknown_calls.is_empty() {
      bits.push(format!("unfollowed calls {}", scope.unknown_calls.join(",")));
    }
    if !scope.uncertain_accesses.is_empty() {
      bits.push(format!("unclassified accesses {}", scope.uncertain_accesses.join(",")));
    }
    if !scope.evaluation_gaps.is_empty() {
      bits.push(format!("unmodeled evaluation at {} site(s)", scope.evaluation_gaps.len()));
    }
    if scope.follow_truncated {
      bits.push("follow depth or recursion truncated".into());
    }
    if bits.is_empty() {
      bits.push("coverage is incomplete".into());
    }
    return format!(
      "`{who}` analysis is incomplete ({}); dependency absence is not established",
      bits.join("; ")
    );
  }
  if tracks.is_empty() && uncertain.is_empty() {
    if does_not_track.is_empty() {
      return format!("`{who}` has no known reactive dependency in the analyzed scope");
    }
    return format!(
      "`{who}` has no known tracked dependency ({} read(s) outside tracking)",
      does_not_track.len()
    );
  }
  if tracks.is_empty() {
    return format!(
      "`{who}` has no proven dependency; soft evidence maybe:{}",
      uncertain.join(",")
    );
  }
  let unconditional =
    tracks.iter().filter(|dep| dep.reason == ScopeTrackReason::Unconditional).count();
  let conditional = tracks.len().saturating_sub(unconditional);
  let mut parts = vec![format!("`{who}` tracks {} dependency path(s)", tracks.len())];
  if unconditional > 0 {
    parts.push(format!("{unconditional} with no modeled guard"));
  }
  if conditional > 0 {
    parts.push(format!("{conditional} conditional"));
  }
  if !does_not_track.is_empty() {
    parts.push(format!("{} not tracked", does_not_track.len()));
  }
  if !uncertain.is_empty() {
    parts.push(format!("maybe:{}", uncertain.join(",")));
  }
  // "a; b; c" style
  let head = parts.remove(0);
  if parts.is_empty() { head } else { format!("{head} ({})", parts.join(", ")) }
}

const fn scope_kind_label(kind: TrackingScopeKind) -> &'static str {
  match kind {
    TrackingScopeKind::WatchEffect => "watch_effect",
    TrackingScopeKind::WatchPostEffect => "watch_post_effect",
    TrackingScopeKind::WatchSyncEffect => "watch_sync_effect",
    TrackingScopeKind::Computed => "computed",
    TrackingScopeKind::WatchSources => "watch_sources",
    TrackingScopeKind::WatchCallback => "watch_callback",
    TrackingScopeKind::EffectScope => "effect_scope",
    TrackingScopeKind::OnScopeDispose => "on_scope_dispose",
    TrackingScopeKind::Render => "render",
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use vue_vet_core::{ReactiveReadFact, ReactiveReadKind, SourceSpan, TrackingScopeKind};

  fn span(offset: usize) -> SourceSpan {
    SourceSpan { offset, length: 4, line: 1, column: 1 }
  }

  fn read(binding: &str, kind: ReactiveReadKind, offset: usize) -> ReactiveReadFact {
    ReactiveReadFact {
      binding: binding.into(),
      property: Some("value".into()),
      kind,
      guards: Vec::new(),
      guarded_by: None,
      span: span(offset),
    }
  }

  #[test]
  fn ordered_scope_results_preserve_insertion_order_when_keys_tie() {
    let first = TrackingScopeFact {
      kind: TrackingScopeKind::Computed,
      callee: "computed".into(),
      span: span(10),
      reads: Vec::new(),
      writes: Vec::new(),
      assignment_only: false,
      binding: Some("first".into()),
      uncertain_accesses: Vec::new(),
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let second = TrackingScopeFact { binding: Some("second".into()), ..first.clone() };
    let rows =
      explain_tracking_scopes_ordered(&[("z.ts", &first), ("a.ts", &second), ("a.ts", &first)]);
    let labels =
      rows.iter().map(|row| (row.module_id.as_str(), row.binding.as_deref())).collect::<Vec<_>>();
    assert_eq!(
      labels,
      [("a.ts", Some("second")), ("a.ts", Some("first")), ("z.ts", Some("first"))]
    );
  }

  #[test]
  fn deps_keep_display_path_reason_offset_order_and_stable_ties() {
    let conditional = |guard: &str, offset| {
      let mut read = read("a", ReactiveReadKind::Conditional, offset);
      read.property = Some("foo".into());
      read.guards.push(vue_vet_core::ReactiveGuardFact {
        binding: guard.into(),
        property: None,
        span: span(offset),
        role: vue_vet_core::ReactiveGuardRole::BranchTest,
      });
      read
    };
    let mut dollar = read("a$", ReactiveReadKind::Conditional, 9);
    dollar.property = Some(String::new());
    let mut always = read("a", ReactiveReadKind::Unconditional, 12);
    always.property = Some("foo".into());
    let scope = TrackingScopeFact {
      kind: TrackingScopeKind::Computed,
      callee: "computed".into(),
      span: span(0),
      reads: vec![
        conditional("z", 6),
        dollar,
        conditional("a", 6),
        conditional("earlier", 2),
        always,
      ],
      writes: Vec::new(),
      assignment_only: false,
      binding: None,
      uncertain_accesses: Vec::new(),
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let explain = explain_tracking_scope("m.ts", &scope);
    let keys = explain
      .tracks
      .iter()
      .map(|dep| {
        (dep.path.as_str(), dep.reason, dep.span.offset, dep.guards.first().map(String::as_str))
      })
      .collect::<Vec<_>>();
    assert_eq!(
      keys,
      [
        ("a$", ScopeTrackReason::Conditional, 9, None),
        ("a.foo", ScopeTrackReason::Unconditional, 12, None),
        ("a.foo", ScopeTrackReason::Conditional, 2, Some("earlier")),
        ("a.foo", ScopeTrackReason::Conditional, 6, Some("z")),
        ("a.foo", ScopeTrackReason::Conditional, 6, Some("a")),
      ]
    );
  }

  #[test]
  fn empty_scope_summarizes_no_dependency() {
    let scope = TrackingScopeFact {
      kind: TrackingScopeKind::Computed,
      callee: "computed".into(),
      span: span(10),
      reads: Vec::new(),
      writes: Vec::new(),
      assignment_only: false,
      binding: Some("label".into()),
      uncertain_accesses: Vec::new(),
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let explain = explain_tracking_scope("App.vue", &scope);
    assert!(explain.tracks.is_empty());
    assert!(explain.summary.contains("no known reactive dependency"));
  }

  #[test]
  fn incomplete_follow_does_not_claim_vue_will_not_rerun() {
    let scope = TrackingScopeFact {
      kind: TrackingScopeKind::Computed,
      callee: "computed".into(),
      span: span(10),
      reads: Vec::new(),
      writes: Vec::new(),
      assignment_only: false,
      binding: Some("result".into()),
      uncertain_accesses: Vec::new(),
      evaluation_gaps: Vec::new(),
      unknown_calls: vec!["readCount".into()],
      follow_truncated: false,
    };
    let explain = explain_tracking_scope("App.vue", &scope);
    assert!(!explain.summary.contains("Vue will not re-run"));
    assert!(!explain.summary.contains("does not read any reactive dependency"));
    assert!(explain.summary.contains("incomplete"));
    assert_eq!(explain.unknown_calls, vec!["readCount".to_string()]);
    assert!(!explain.analysis_complete);
  }

  #[test]
  fn splits_tracked_and_outside() {
    let scope = TrackingScopeFact {
      kind: TrackingScopeKind::WatchEffect,
      callee: "watchEffect".into(),
      span: span(0),
      reads: vec![
        read("count", ReactiveReadKind::Unconditional, 1),
        read("other", ReactiveReadKind::OutsideTracking, 2),
      ],
      writes: Vec::new(),
      assignment_only: false,
      binding: None,
      uncertain_accesses: vec!["maybeRoot".into()],
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let explain = explain_tracking_scope("m.ts", &scope);
    assert_eq!(explain.tracks.len(), 1);
    assert_eq!(explain.tracks.first().map(|dep| dep.path.as_str()), Some("count.value"));
    assert_eq!(explain.does_not_track.len(), 1);
    assert!(!explain.analysis_complete);
    assert!(explain.summary.contains("incomplete"));
    assert_eq!(explain.uncertain, vec!["maybeRoot".to_string()]);
  }

  #[test]
  fn select_by_binding_and_offset() {
    let scope = TrackingScopeFact {
      kind: TrackingScopeKind::Computed,
      callee: "computed".into(),
      span: span(42),
      reads: Vec::new(),
      writes: Vec::new(),
      assignment_only: false,
      binding: Some("doubled".into()),
      uncertain_accesses: Vec::new(),
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let graph = ReactivityGraph { scopes: vec![scope], ..ReactivityGraph::default() };
    assert_eq!(select_tracking_scopes("App.vue", &graph, "doubled").len(), 1);
    assert_eq!(select_tracking_scopes("App.vue", &graph, "App.vue:doubled").len(), 1);
    assert_eq!(select_tracking_scopes("App.vue", &graph, "@42").len(), 1);
    assert_eq!(select_tracking_scopes("App.vue", &graph, "computed@42").len(), 1);
    assert!(select_tracking_scopes("App.vue", &graph, "missing").is_empty());
  }

  #[test]
  fn at_offset_falls_back_to_tightest_covering_scope() {
    let inner = TrackingScopeFact {
      kind: TrackingScopeKind::Computed,
      callee: "computed".into(),
      span: SourceSpan { offset: 20, length: 10, line: 1, column: 21 },
      reads: Vec::new(),
      writes: Vec::new(),
      assignment_only: false,
      binding: Some("inner".into()),
      uncertain_accesses: Vec::new(),
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let outer = TrackingScopeFact {
      kind: TrackingScopeKind::WatchEffect,
      callee: "watchEffect".into(),
      span: SourceSpan { offset: 10, length: 40, line: 1, column: 11 },
      reads: Vec::new(),
      writes: Vec::new(),
      assignment_only: false,
      binding: None,
      uncertain_accesses: Vec::new(),
      unknown_calls: Vec::new(),
      evaluation_gaps: Vec::new(),
      follow_truncated: false,
    };
    let graph = ReactivityGraph { scopes: vec![outer, inner], ..ReactivityGraph::default() };

    let start = select_tracking_scopes("App.vue", &graph, "@20");
    assert_eq!(start.len(), 1);
    assert_eq!(start.first().and_then(|scope| scope.binding.as_deref()), Some("inner"));

    let mid = select_tracking_scopes("App.vue", &graph, "@25");
    assert_eq!(mid.len(), 1, "mid-span @offset must pick the tightest covering scope");
    assert_eq!(mid.first().and_then(|scope| scope.binding.as_deref()), Some("inner"));

    let outer_only = select_tracking_scopes("App.vue", &graph, "@15");
    assert_eq!(outer_only.len(), 1);
    assert_eq!(outer_only.first().map(|scope| scope.callee.as_str()), Some("watchEffect"));

    let qualified = select_tracking_scopes("src/App.vue", &graph, "App.vue:@25");
    assert_eq!(qualified.first().and_then(|scope| scope.binding.as_deref()), Some("inner"));

    assert!(select_tracking_scopes("App.vue", &graph, "@99").is_empty());
    assert!(
      select_tracking_scopes("App.vue", &graph, "computed@25").is_empty(),
      "callee@offset stays exact-start"
    );
  }

  #[test]
  fn query_module_prefix_only_splits_colon_forms() {
    assert_eq!(query_module_prefix("App.vue:label"), Some("App.vue"));
    assert_eq!(query_module_prefix("src/App.vue:@25"), Some("src/App.vue"));
    assert_eq!(query_module_prefix("App.vue:"), Some("App.vue"));
    assert_eq!(query_module_prefix("@25"), None);
    assert_eq!(query_module_prefix("computed@25"), None);
    assert_eq!(query_module_prefix("label"), None);
  }
}
