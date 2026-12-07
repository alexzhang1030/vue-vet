//! Tracking-scope reads: collection, guards, branch coverage, and classification.

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::{
  AstKind,
  ast::{
    Argument, BinaryOperator, BindingPattern, Expression, FunctionBody, IdentifierReference,
    LogicalOperator, Statement, TryStatement, UnaryOperator, VariableDeclarationKind,
  },
};
use oxc_semantic::{NodeId, Semantic};
use oxc_span::{GetSpan, Span};
use vue_vet_core::{
  ReactiveBindingFact, ReactiveGuardCondition, ReactiveGuardFact, ReactiveGuardRole,
  ReactiveReadFact, ReactiveReadKind, ScriptKind,
};

use super::{
  ComposableShapeMap,
  bindings::AmbientCallHandles,
  branch_hygiene,
  context::ScopeNodeIndex,
  follow::{
    FileTraceIndex, FollowOutside, follow_local_callees, innermost_function_id,
    local_helper_calls_by_owner,
  },
  kinds::{reference_resolves_to_binding, resolved_vue_callee, source_span, span_contains},
  writes::function_body_of,
};

/// Borrowed inputs shared by the scope read, write, and uncertain collectors.
#[derive(Clone, Copy)]
pub(super) struct ScopeCtx<'a> {
  pub semantic: &'a Semantic<'a>,
  pub reactive_bindings: &'a [ReactiveBindingFact],
  pub composable_instances: &'a ComposableShapeMap,
  pub script_offset: usize,
}

#[derive(Clone, Debug)]
pub(super) struct RawReactiveRead {
  node_id: NodeId,
  binding: String,
  property: Option<String>,
  span: Span,
  outside_tracking: bool,
  /// Follow hops from this read out to the tracking scope. Each hop is the
  /// `CallExpression` set in that caller. Empty for reads already in the scope.
  caller_hops: Vec<Vec<NodeId>>,
}

impl RawReactiveRead {
  fn local(
    node_id: NodeId,
    binding: impl Into<String>,
    property: Option<String>,
    span: Span,
    outside_tracking: bool,
  ) -> Self {
    Self {
      node_id,
      binding: binding.into(),
      property,
      span,
      outside_tracking,
      caller_hops: Vec::new(),
    }
  }
}

#[derive(Debug)]
pub(super) struct RawGuard {
  read: RawReactiveRead,
  role: ReactiveGuardRole,
  condition: Option<Box<RawCondition>>,
}

#[derive(Debug)]
struct RawCondition {
  predicate: Option<Box<str>>,
  expected: bool,
  span: Span,
}

pub(super) fn collect_scope_reads(
  ctx: &ScopeCtx<'_>,
  scope_id: NodeId,
  imported_bindings: &BTreeMap<String, (String, String)>,
  ambient_call_handles: &AmbientCallHandles,
  index: &FileTraceIndex,
) -> Vec<RawReactiveRead> {
  let mut visiting = BTreeSet::new();
  visiting.insert(scope_id);
  collect_scope_reads_bounded(
    ctx,
    scope_id,
    imported_bindings,
    ambient_call_handles,
    0,
    &mut visiting,
    index,
  )
}

fn collect_scope_reads_bounded(
  ctx: &ScopeCtx<'_>,
  scope_id: NodeId,
  imported_bindings: &BTreeMap<String, (String, String)>,
  ambient_call_handles: &AmbientCallHandles,
  depth: u32,
  visiting: &mut BTreeSet<NodeId>,
  index: &FileTraceIndex,
) -> Vec<RawReactiveRead> {
  let mut reads = collect_scope_reads_local(
    ctx,
    scope_id,
    imported_bindings,
    ambient_call_handles,
    index.nodes(),
  );

  // Same-file zero-arg helpers contribute ambient tracking reads (Vue's
  // activeEffect). `then()` / `nextTick`-only calls stay outside-tracking.
  follow_local_callees(
    index.callees(),
    scope_id,
    depth,
    visiting,
    FollowOutside::Mark,
    |callee_id, call_outside, next_depth, call_sites, visiting| {
      let mut nested = collect_scope_reads_bounded(
        ctx,
        callee_id,
        imported_bindings,
        ambient_call_handles,
        next_depth,
        visiting,
        index,
      );
      for read in &mut nested {
        if call_outside {
          read.outside_tracking = true;
        }
        read.caller_hops.push(call_sites.to_vec());
      }
      reads.extend(nested);
    },
  );

  reads.sort_by_key(|read| read.span.start);
  reads
}

fn collect_scope_reads_local(
  ctx: &ScopeCtx<'_>,
  scope_id: NodeId,
  imported_bindings: &BTreeMap<String, (String, String)>,
  ambient_call_handles: &AmbientCallHandles,
  nodes: &ScopeNodeIndex,
) -> Vec<RawReactiveRead> {
  let ScopeCtx { semantic, reactive_bindings, composable_instances, script_offset } = *ctx;
  let mut reads = Vec::new();
  for owned in nodes.members(scope_id) {
    if let Some(read) = local_member_read(
      semantic,
      owned.id,
      owned.outside,
      reactive_bindings,
      composable_instances,
      script_offset,
    ) {
      reads.push(read);
    }
  }
  for owned in nodes.calls(scope_id) {
    if let Some(read) = local_unwrap_read(
      semantic,
      owned.id,
      owned.outside,
      reactive_bindings,
      imported_bindings,
      script_offset,
    ) {
      reads.push(read);
    }
  }

  // Bare identifier reads of Reactive / ShallowReactive bindings (Vue 3.5 props
  // destructure, `reactive()` locals). Ref-like still require `.value` / unref /
  // toValue above. Skip identifiers that are the object of a member expression —
  // those already contributed a member read.
  for owned in nodes.idents(scope_id) {
    let AstKind::IdentifierReference(identifier) = semantic.nodes().kind(owned.id) else {
      continue;
    };
    if identifier_is_member_object(semantic, owned.id) {
      continue;
    }
    let Some(binding) = reactive_bindings.iter().find(|binding| {
      binding.name == identifier.name.as_str()
        && reference_resolves_to_binding(semantic, identifier, binding, script_offset)
        && !binding.kind.is_ref_like()
    }) else {
      continue;
    };
    reads.push(RawReactiveRead::local(
      owned.id,
      binding.name.clone(),
      None,
      identifier.span,
      owned.outside,
    ));
  }

  // Named API bag methods (`const { t } = useI18n()`): inject precomputed ambient reads.
  for owned in nodes.calls(scope_id) {
    let AstKind::CallExpression(call) = semantic.nodes().kind(owned.id) else {
      continue;
    };
    let Some(identifier) = call.callee.get_identifier_reference() else {
      continue;
    };
    let Some(ambient) = resolve_ambient_call_handle(semantic, identifier, ambient_call_handles)
    else {
      continue;
    };
    for (binding, property) in ambient {
      reads.push(RawReactiveRead::local(
        owned.id,
        binding.clone(),
        property.clone(),
        call.span,
        owned.outside,
      ));
    }
  }

  reads
}

fn local_member_read(
  semantic: &oxc_semantic::Semantic<'_>,
  member_id: NodeId,
  outside_tracking: bool,
  reactive_bindings: &[ReactiveBindingFact],
  composable_instances: &ComposableShapeMap,
  script_offset: usize,
) -> Option<RawReactiveRead> {
  let kind = semantic.nodes().kind(member_id);
  // Nested composable instance: bag.field.value
  if let AstKind::StaticMemberExpression(outer) = kind
    && outer.property.name.as_str() == "value"
    && let Expression::StaticMemberExpression(inner) = &outer.object
    && let Some(instance) = inner.object.get_identifier_reference()
    && let Some(shape) = composable_instances.get(instance.name.as_str())
    && let Some(kind) = shape.get(inner.property.name.as_str())
    && kind.is_ref_like()
  {
    return Some(RawReactiveRead::local(
      member_id,
      inner.property.name.to_string(),
      Some("value".into()),
      outer.span,
      outside_tracking,
    ));
  }

  // Nested composable instance: bag.field for non-ref-like kinds
  if let AstKind::StaticMemberExpression(member) = kind
    && let Some(instance) = member.object.get_identifier_reference()
    && let Some(shape) = composable_instances.get(instance.name.as_str())
    && let Some(kind) = shape.get(member.property.name.as_str())
    && !kind.is_ref_like()
  {
    return Some(RawReactiveRead::local(
      member_id,
      member.property.name.to_string(),
      Some(member.property.name.to_string()),
      member.span,
      outside_tracking,
    ));
  }

  let (object, property, member_span) = match kind {
    AstKind::StaticMemberExpression(member) => (
      member.object.get_identifier_reference()?,
      Some(member.property.name.to_string()),
      member.span,
    ),
    AstKind::ComputedMemberExpression(member) => (
      member.object.get_identifier_reference()?,
      member.static_property_name().map(|name| name.to_string()),
      member.span,
    ),
    _ => return None,
  };
  let binding = reactive_bindings.iter().find(|binding| {
    binding.name == object.name.as_str()
      && reference_resolves_to_binding(semantic, object, binding, script_offset)
      && (!binding.kind.is_ref_like() || property.as_deref() == Some("value"))
  })?;
  Some(RawReactiveRead::local(
    member_id,
    binding.name.clone(),
    property,
    member_span,
    outside_tracking,
  ))
}

pub(super) fn member_is_classified_read(
  semantic: &oxc_semantic::Semantic<'_>,
  member_id: NodeId,
  reactive_bindings: &[ReactiveBindingFact],
  composable_instances: &ComposableShapeMap,
  script_offset: usize,
) -> bool {
  local_member_read(
    semantic,
    member_id,
    false,
    reactive_bindings,
    composable_instances,
    script_offset,
  )
  .is_some()
}

fn local_unwrap_read(
  semantic: &oxc_semantic::Semantic<'_>,
  call_id: NodeId,
  outside_tracking: bool,
  reactive_bindings: &[ReactiveBindingFact],
  imported_bindings: &BTreeMap<String, (String, String)>,
  script_offset: usize,
) -> Option<RawReactiveRead> {
  // `unref(x)` / `toValue(x)` track ref-like bindings (runtime reads `.value`).
  // `toValue(() => …)` is handled via `is_to_value_getter_callback` so nested
  // member reads stay in the parent tracking scope.
  let AstKind::CallExpression(call) = semantic.nodes().kind(call_id) else {
    return None;
  };
  let callee = resolved_vue_callee(semantic, &call.callee, imported_bindings, ScriptKind::Setup)?;
  if !matches!(callee.as_str(), "unref" | "toValue") {
    return None;
  }
  let argument = call.arguments.first().and_then(Argument::as_expression)?;
  let identifier = argument.get_identifier_reference()?;
  let binding = reactive_bindings.iter().find(|binding| {
    binding.name == identifier.name.as_str()
      && reference_resolves_to_binding(semantic, identifier, binding, script_offset)
      && binding.kind.is_ref_like()
  })?;
  Some(RawReactiveRead::local(
    call_id,
    binding.name.clone(),
    Some("value".into()),
    call.span,
    outside_tracking,
  ))
}

/// Resolve a bare call to a registered ambient-on-call method handle.
fn resolve_ambient_call_handle<'a>(
  semantic: &oxc_semantic::Semantic<'_>,
  identifier: &IdentifierReference<'_>,
  ambient_call_handles: &'a AmbientCallHandles,
) -> Option<&'a [(String, Option<String>)]> {
  let handles = ambient_call_handles.get(identifier.name.as_str())?;
  let reference_id = identifier.reference_id.get()?;
  let symbol_id = semantic.scoping().get_reference(reference_id).symbol_id()?;
  let site_decl = symbol_declaration_site_decl(semantic, symbol_id)?;
  handles
    .iter()
    .find(|handle| handle.site_decl == site_decl)
    .map(|handle| handle.ambient.as_slice())
}

/// Anchor node for a binding symbol — `VariableDeclarator` when oxc surfaces that
/// for object-pattern locals (shared by the whole destructure).
fn symbol_declaration_site_decl(
  semantic: &oxc_semantic::Semantic<'_>,
  symbol_id: oxc_semantic::SymbolId,
) -> Option<NodeId> {
  let decl = semantic.symbol_declaration(symbol_id);
  match decl.kind() {
    AstKind::VariableDeclarator(_) => Some(decl.id()),
    AstKind::BindingIdentifier(_) => semantic
      .nodes()
      .ancestor_ids(decl.id())
      .find(|&id| matches!(semantic.nodes().kind(id), AstKind::VariableDeclarator(_))),
    _ => None,
  }
}

/// True when this identifier is `obj` in `obj.prop` / `obj[prop]` (already covered
/// by member-expression reads). Computed keys (`obj[key]`) stay bare reads.
fn identifier_is_member_object(semantic: &oxc_semantic::Semantic<'_>, ident_id: NodeId) -> bool {
  let AstKind::IdentifierReference(identifier) = semantic.nodes().kind(ident_id) else {
    return false;
  };
  match semantic.nodes().parent_kind(ident_id) {
    AstKind::StaticMemberExpression(member) => {
      member.object.get_identifier_reference().is_some_and(|object| object.span == identifier.span)
    }
    AstKind::ComputedMemberExpression(member) => {
      member.object.get_identifier_reference().is_some_and(|object| object.span == identifier.span)
    }
    _ => false,
  }
}

/// Control flow can gate a read even if its predicate is not a Vue dependency.
#[derive(Default)]
struct PathGuards {
  conditional: bool,
  reactive: Vec<RawGuard>,
}

fn push_guard_reads(
  semantic: &Semantic<'_>,
  guards: &mut PathGuards,
  reads: &[RawReactiveRead],
  predicate: &Expression<'_>,
  role: ReactiveGuardRole,
  branch: Option<bool>,
) {
  guards.conditional = true;
  let mut aliases = Vec::new();
  collect_guard_inputs(semantic, predicate, &mut aliases);
  let predicate_span = predicate.span();
  let mut normalized = None;
  for read in reads.iter().filter(|read| {
    !read.outside_tracking
      && (span_contains(predicate_span, read.span)
        || (read.caller_hops.is_empty() && aliases.contains(&read.span)))
  }) {
    if let Some(existing) = guards.reactive.iter_mut().find(|guard| {
      guard.read.binding == read.binding
        && guard.read.property == read.property
        && guard.read.span == read.span
    }) {
      if let Some(condition) = &mut existing.condition {
        // The same snapshot can control several ancestors. A single input
        // row cannot represent that conjunction without losing evidence.
        condition.predicate = None;
      }
      continue;
    }
    let condition = branch.map(|expected| {
      let predicate =
        normalized.get_or_insert_with(|| normalize_predicate(semantic, reads, predicate, 8));
      Box::new(RawCondition { predicate: predicate.clone(), expected, span: predicate_span })
    });
    guards.reactive.push(RawGuard { read: read.clone(), role, condition });
  }
}

/// Model source shape, not JavaScript equivalence. In particular, do not
/// commute conjunctions (order affects tracking) or infer runtime types.
fn normalize_predicate(
  semantic: &Semantic<'_>,
  reads: &[RawReactiveRead],
  expr: &Expression<'_>,
  depth: u8,
) -> Option<Box<str>> {
  let next = depth.checked_sub(1)?;
  let expr = predicate_operand(expr);
  let render = |value| normalize_predicate(semantic, reads, value, next);
  match expr {
    Expression::LogicalExpression(logical) if logical.operator == LogicalOperator::And => {
      let left = render(&logical.left)?;
      let right = render(&logical.right)?;
      let text = format!("{left} && {right}");
      (text.len() <= 256).then(|| text.into_boxed_str())
    }
    Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
      Some(format!("!({})", render(&unary.argument)?).into_boxed_str())
    }
    Expression::BinaryExpression(binary) => {
      let left = predicate_read(semantic, reads, &binary.left)?;
      let right = match predicate_operand(&binary.right) {
        Expression::NumericLiteral(value) if value.value.is_finite() => value.value.to_string(),
        Expression::StringLiteral(value)
          if value.value.len() <= 64
            && matches!(
              binary.operator,
              BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
            ) =>
        {
          format!("{:?}", value.value.as_str())
        }
        Expression::BooleanLiteral(value)
          if matches!(
            binary.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
          ) =>
        {
          value.value.to_string()
        }
        _ => return None,
      };
      let operator = match binary.operator {
        BinaryOperator::StrictEquality => "===",
        BinaryOperator::StrictInequality => "!==",
        BinaryOperator::LessThan => "<",
        BinaryOperator::LessEqualThan => "<=",
        BinaryOperator::GreaterThan => ">",
        BinaryOperator::GreaterEqualThan => ">=",
        _ => return None,
      };
      let text = format!("{left} {operator} {right}");
      (text.len() <= 256).then(|| text.into_boxed_str())
    }
    _ => predicate_read(semantic, reads, expr),
  }
}

fn predicate_operand<'a, 'b>(mut expr: &'a Expression<'b>) -> &'a Expression<'b> {
  while let Expression::ParenthesizedExpression(paren) = expr {
    expr = &paren.expression;
  }
  expr
}

fn predicate_read(
  semantic: &Semantic<'_>,
  reads: &[RawReactiveRead],
  expr: &Expression<'_>,
) -> Option<Box<str>> {
  let expr = predicate_operand(expr);
  let (direct, snapshot) = match expr {
    Expression::Identifier(reference) => (reference.span, guard_snapshot_read(semantic, reference)),
    Expression::StaticMemberExpression(member)
      if !member.optional && member.object.get_identifier_reference().is_some() =>
    {
      (member.span, None)
    }
    _ => return None,
  };
  let mut matched = reads.iter().filter(|read| {
    !read.outside_tracking
      && read.caller_hops.is_empty()
      && (read.span == direct || snapshot == Some(read.span))
  });
  let read = matched.next()?;
  if matched.next().is_some() || read.binding.contains('@') {
    return None;
  }
  let size = read.binding.len() + read.property.as_ref().map_or(0, |property| property.len() + 1);
  if size > 96 {
    return None;
  }
  Some(read.property.as_ref().map_or_else(
    || read.binding.as_str().into(),
    |property| format!("{}.{property}", read.binding).into_boxed_str(),
  ))
}

/// A local constant snapshot can feed a predicate without a second Vue read.
/// Follow only a direct, static member initializer in the same function body.
/// The evidence stays at the original reactive access, not the alias reference.
fn collect_guard_inputs(semantic: &Semantic<'_>, expr: &Expression<'_>, spans: &mut Vec<Span>) {
  match expr {
    Expression::BinaryExpression(binary) => {
      collect_guard_inputs(semantic, &binary.left, spans);
      collect_guard_inputs(semantic, &binary.right, spans);
    }
    Expression::LogicalExpression(logical) => {
      collect_guard_inputs(semantic, &logical.left, spans);
      collect_guard_inputs(semantic, &logical.right, spans);
    }
    Expression::UnaryExpression(unary) => collect_guard_inputs(semantic, &unary.argument, spans),
    Expression::ParenthesizedExpression(paren) => {
      collect_guard_inputs(semantic, &paren.expression, spans);
    }
    Expression::Identifier(reference) => {
      if let Some(span) = guard_snapshot_read(semantic, reference) {
        spans.push(span);
      }
    }
    _ => {}
  }
}

fn guard_snapshot_read(
  semantic: &Semantic<'_>,
  reference: &IdentifierReference<'_>,
) -> Option<Span> {
  let symbol = semantic.scoping().get_reference(reference.reference_id.get()?).symbol_id()?;
  let declarator_id = symbol_declaration_site_decl(semantic, symbol)?;
  let AstKind::VariableDeclarator(declarator) = semantic.nodes().kind(declarator_id) else {
    return None;
  };
  if declarator.kind != VariableDeclarationKind::Const
    || !matches!(declarator.id, BindingPattern::BindingIdentifier(_))
    || declarator.span.end > reference.span.start
    || !matches!(
      semantic.nodes().parent_kind(semantic.nodes().parent_id(declarator_id)),
      AstKind::FunctionBody(_)
    )
    || innermost_function_id(semantic, declarator_id)
      != innermost_function_id(semantic, reference.node_id.get())
  {
    return None;
  }
  let Expression::StaticMemberExpression(member) = declarator.init.as_ref()? else {
    return None;
  };
  (!member.optional && member.object.get_identifier_reference().is_some()).then_some(member.span)
}

/// Which explicit completions can bypass the target from this lexical region.
#[derive(Clone, Copy)]
struct ExitPath {
  returns: bool,
  throws: bool,
}

impl ExitPath {
  const BOTH: Self = Self { returns: true, throws: true };
}

#[derive(Clone, Copy)]
enum AbruptExit {
  Return,
  Throw,
}

fn single_exit(statement: &Statement<'_>) -> Option<AbruptExit> {
  match statement {
    Statement::ReturnStatement(_) => Some(AbruptExit::Return),
    Statement::ThrowStatement(_) => Some(AbruptExit::Throw),
    Statement::BlockStatement(block) => match block.body.as_slice() {
      [only] => single_exit(only),
      _ => None,
    },
    _ => None,
  }
}

const fn exits_before_read(path: ExitPath, exit: AbruptExit) -> bool {
  match exit {
    AbruptExit::Return => path.returns,
    AbruptExit::Throw => path.throws,
  }
}

fn collect_prefix_early_exits(
  semantic: &Semantic<'_>,
  statements: &[Statement<'_>],
  read_start: u32,
  reads: &[RawReactiveRead],
  guards: &mut PathGuards,
  exits: ExitPath,
) {
  for statement in statements {
    if statement.span().start >= read_start {
      break;
    }
    match statement {
      // Only statements fully before the read can guard it. Reads inside the
      // `if` test itself remain unconditional relative to that early exit.
      Statement::IfStatement(guard)
        if guard.span.end <= read_start
          && guard.alternate.is_none()
          && single_exit(&guard.consequent).is_some_and(|exit| exits_before_read(exits, exit)) =>
      {
        push_guard_reads(semantic, guards, reads, &guard.test, ReactiveGuardRole::EarlyExit, None);
      }
      Statement::BlockStatement(block) => {
        collect_prefix_early_exits(semantic, &block.body, read_start, reads, guards, exits);
      }
      Statement::TryStatement(stmt) => {
        collect_try_prefix(semantic, stmt, read_start, reads, guards, exits);
      }
      _ => {}
    }
  }
}

// Keep the exceptional path out of the common prefix walk.
#[cold]
fn collect_try_prefix(
  semantic: &Semantic<'_>,
  stmt: &TryStatement<'_>,
  read_start: u32,
  reads: &[RawReactiveRead],
  guards: &mut PathGuards,
  exits: ExitPath,
) {
  // A local abrupt end skips the rest of the same region. In particular, a
  // locally caught throw can still bypass a read later in the *try body*.
  let region = if read_start < stmt.block.span.end {
    Some(&stmt.block.body)
  } else if let Some(handler) = &stmt.handler
    && read_start < handler.span.end
  {
    Some(&handler.body.body)
  } else if let Some(finalizer) = &stmt.finalizer
    && read_start < finalizer.span.end
  {
    Some(&finalizer.body)
  } else {
    None
  };
  if let Some(region) = region {
    collect_prefix_early_exits(semantic, region, read_start, reads, guards, ExitPath::BOTH);
    return;
  }

  if let Some(finalizer) = &stmt.finalizer {
    collect_prefix_early_exits(semantic, &finalizer.body, read_start, reads, guards, exits);
    // A finalizer runs even after a return/throw and can replace that
    // completion (including via a labeled break). Only carry an earlier
    // completion through finalizers in this explicit fall-through subset.
    if !finalizer.body.iter().all(no_explicit_transfer) {
      return;
    }
  }

  let throws =
    stmt.handler.as_ref().map_or(exits.throws, |handler| match handler.body.body.as_slice() {
      [only] => single_exit(only).is_some_and(|exit| exits_before_read(exits, exit)),
      _ => false,
    });
  let body_exits = ExitPath { returns: exits.returns, throws };
  collect_prefix_early_exits(semantic, &stmt.block.body, read_start, reads, guards, body_exits);
  if let Some(handler) = &stmt.handler {
    collect_prefix_early_exits(semantic, &handler.body.body, read_start, reads, guards, exits);
  }
}

fn no_explicit_transfer(statement: &Statement<'_>) -> bool {
  match statement {
    Statement::ExpressionStatement(_)
    | Statement::EmptyStatement(_)
    | Statement::VariableDeclaration(_) => true,
    Statement::BlockStatement(block) => block.body.iter().all(no_explicit_transfer),
    _ => false,
  }
}

fn path_guards(
  semantic: &oxc_semantic::Semantic<'_>,
  scope_id: NodeId,
  body: Option<&FunctionBody<'_>>,
  reads: &[RawReactiveRead],
  read: &RawReactiveRead,
) -> PathGuards {
  let mut guards = PathGuards::default();

  if let Some(body) = body {
    collect_prefix_early_exits(
      semantic,
      &body.statements,
      read.span.start,
      reads,
      &mut guards,
      ExitPath::BOTH,
    );
  }

  for ancestor_id in semantic.nodes().ancestor_ids(read.node_id) {
    if ancestor_id == scope_id {
      break;
    }
    match semantic.nodes().kind(ancestor_id) {
      AstKind::IfStatement(statement) => {
        let in_branch = span_contains(statement.consequent.span(), read.span)
          || statement
            .alternate
            .as_ref()
            .is_some_and(|alternate| span_contains(alternate.span(), read.span));
        if in_branch {
          if branch_pair_covers_read(
            semantic,
            ancestor_id,
            reads,
            read,
            statement.consequent.span(),
            statement.alternate.as_ref().map(oxc_span::GetSpan::span),
          ) {
            continue;
          }
          push_guard_reads(
            semantic,
            &mut guards,
            reads,
            &statement.test,
            ReactiveGuardRole::BranchTest,
            Some(span_contains(statement.consequent.span(), read.span)),
          );
        }
      }
      AstKind::ConditionalExpression(expression) => {
        if span_contains(expression.consequent.span(), read.span)
          || span_contains(expression.alternate.span(), read.span)
        {
          if branch_pair_covers_read(
            semantic,
            ancestor_id,
            reads,
            read,
            expression.consequent.span(),
            Some(expression.alternate.span()),
          ) {
            continue;
          }
          push_guard_reads(
            semantic,
            &mut guards,
            reads,
            &expression.test,
            ReactiveGuardRole::BranchTest,
            Some(span_contains(expression.consequent.span(), read.span)),
          );
        }
      }
      AstKind::LogicalExpression(expression)
        if span_contains(expression.right.span(), read.span) =>
      {
        push_guard_reads(
          semantic,
          &mut guards,
          reads,
          &expression.left,
          ReactiveGuardRole::ShortCircuit,
          None,
        );
      }
      AstKind::SwitchCase(case) if span_contains(case.span, read.span) => {
        let switch_id = semantic.nodes().parent_id(ancestor_id);
        if let AstKind::SwitchStatement(switch_statement) = semantic.nodes().kind(switch_id) {
          push_guard_reads(
            semantic,
            &mut guards,
            reads,
            &switch_statement.discriminant,
            ReactiveGuardRole::SwitchDiscriminant,
            None,
          );
        }
      }
      _ => {}
    }
  }

  guards.reactive.sort_by_key(|guard| guard.read.span.start);
  guards
}

impl branch_hygiene::BranchReadView for RawReactiveRead {
  fn binding(&self) -> &str {
    self.binding.as_str()
  }
  fn property(&self) -> Option<&str> {
    self.property.as_deref()
  }
  fn span_start(&self) -> u32 {
    self.span.start
  }
  fn span_end(&self) -> u32 {
    self.span.end
  }
  fn outside_tracking(&self) -> bool {
    self.outside_tracking
  }
}

/// Strip a branch guard only with a resolved, reached witness in each arm.
fn branch_pair_covers_read(
  semantic: &Semantic<'_>,
  branch: NodeId,
  reads: &[RawReactiveRead],
  read: &RawReactiveRead,
  left: Span,
  right: Option<Span>,
) -> bool {
  let Some(symbol) = branch_read_symbol(semantic, read) else {
    return false;
  };
  branch_hygiene::branch_pair_covers_read(
    reads,
    read.binding.as_str(),
    read.property.as_deref(),
    branch_hygiene::SpanRange { start: left.start, end: left.end },
    right.map(|span| branch_hygiene::SpanRange { start: span.start, end: span.end }),
    |candidate, arm| {
      branch_read_symbol(semantic, candidate) == Some(symbol)
        && reaches_in_branch_arm(semantic, candidate.node_id, branch, arm)
    },
  )
}

fn branch_read_symbol(
  semantic: &Semantic<'_>,
  read: &RawReactiveRead,
) -> Option<oxc_semantic::SymbolId> {
  let reference = match semantic.nodes().kind(read.node_id) {
    AstKind::IdentifierReference(reference) => reference,
    // A single static member is enough for this proof. A graph's leaf label
    // alone cannot distinguish instance paths, dynamic keys, or shadowing.
    AstKind::StaticMemberExpression(member) if !member.optional => {
      member.object.get_identifier_reference()?
    }
    // Bounded helper-follow uses the call as a proxy for the same read.
    AstKind::CallExpression(call) if !call.optional => call.callee.get_identifier_reference()?,
    _ => return None,
  };
  semantic.scoping().get_reference(reference.reference_id.get()?).symbol_id()
}

fn reaches_in_branch_arm(
  semantic: &Semantic<'_>,
  mut child: NodeId,
  branch: NodeId,
  arm: branch_hygiene::SpanRange,
) -> bool {
  let nodes = semantic.nodes();
  for parent in nodes.ancestor_ids(child) {
    let child_span = nodes.kind(child).span();
    if parent == branch {
      return child_span.start == arm.start && child_span.end == arm.end;
    }
    let reached = match nodes.kind(parent) {
      AstKind::ParenthesizedExpression(_)
      | AstKind::ExpressionStatement(_)
      | AstKind::ReturnStatement(_) => true,
      AstKind::StaticMemberExpression(member) => {
        !member.optional && member.object.span() == child_span
      }
      // Allow the first argument of the ordinary String builtin (the existing
      // stringify-in-each-arm case), not an arbitrary or optional call.
      AstKind::CallExpression(call) => {
        !call.optional
          && call.arguments.first().is_some_and(|arg| arg.span() == child_span)
          && call.callee.get_identifier_reference().is_some_and(|reference| {
            reference.name == "String"
              && reference
                .reference_id
                .get()
                .is_some_and(|id| semantic.scoping().get_reference(id).symbol_id().is_none())
          })
      }
      // Later statements have not been proved to run: earlier ones can
      // return, throw, suspend, or turn off Vue tracking.
      AstKind::BlockStatement(block) => {
        block.body.first().is_some_and(|statement| statement.span() == child_span)
      }
      _ => false,
    };
    if !reached {
      return false;
    }
    child = parent;
  }
  false
}

/// Per-tracking-scope await facts. Pause events live in [`ScopeIrIndex`]
/// so helper bodies are not compared against the caller by file offset.
pub(super) struct TrackingScopeIR {
  /// Ends of top-level `await` expressions owned by this scope (sorted ascending).
  await_ends: Vec<u32>,
}

/// File-level await + pause IR. Built once; [`classify_scope_reads`] looks up.
///
/// Await ownership is a third rule — first Function/Arrow, but `if` / ternary /
/// `&&` drop the await (top-level only). Do not unify with [`super::context::ScopeNodeIndex`].
pub(super) struct ScopeIrIndex {
  awaits: BTreeMap<NodeId, Vec<u32>>,
  direct_awaits: BTreeMap<NodeId, Vec<u32>>,
  pause_irs: BTreeMap<NodeId, Vec<(u32, bool)>>,
}

impl ScopeIrIndex {
  pub(super) fn build(
    semantic: &Semantic<'_>,
    imported_bindings: &BTreeMap<String, (String, String)>,
  ) -> Self {
    let (awaits, direct_awaits) = index_await_ends(semantic);
    Self { awaits, direct_awaits, pause_irs: build_function_pause_irs(semantic, imported_bindings) }
  }

  /// Exclude only a proven suspension, not an await inside a branch or loop.
  pub(super) fn is_after_direct_await(&self, scope: NodeId, start: u32) -> bool {
    self.direct_awaits.get(&scope).and_then(|ends| ends.first()).is_some_and(|end| *end <= start)
  }

  fn tracking_ir(&self, scope_id: NodeId) -> TrackingScopeIR {
    TrackingScopeIR { await_ends: self.awaits.get(&scope_id).cloned().unwrap_or_default() }
  }

  const fn pause_irs(&self) -> &BTreeMap<NodeId, Vec<(u32, bool)>> {
    &self.pause_irs
  }
}

type ScopeAwaitEnds = BTreeMap<NodeId, Vec<u32>>;

fn index_await_ends(semantic: &Semantic<'_>) -> (ScopeAwaitEnds, ScopeAwaitEnds) {
  let nodes = semantic.nodes();
  let mut awaits = ScopeAwaitEnds::new();
  let mut direct = ScopeAwaitEnds::new();
  for (node_id, node) in nodes.iter_enumerated() {
    let AstKind::AwaitExpression(await_expression) = node.kind() else {
      continue;
    };
    let statement = nodes.parent_id(node_id);
    if matches!(nodes.kind(statement), AstKind::ExpressionStatement(_)) {
      let body = nodes.parent_id(statement);
      if matches!(nodes.kind(body), AstKind::FunctionBody(_)) {
        direct.entry(nodes.parent_id(body)).or_default().push(await_expression.span.end);
      }
    }
    if let Some(owner) = tracking_await_owner(semantic, node_id) {
      awaits.entry(owner).or_default().push(await_expression.span.end);
    }
  }
  for ends in awaits.values_mut().chain(direct.values_mut()) {
    ends.sort_unstable();
  }
  (awaits, direct)
}

/// Inverse of [`scope_owns_await`]: first Function/Arrow, unless an `if` /
/// ternary / logical sits in between.
fn tracking_await_owner(semantic: &Semantic<'_>, await_id: NodeId) -> Option<NodeId> {
  for ancestor_id in semantic.nodes().ancestor_ids(await_id) {
    match semantic.nodes().kind(ancestor_id) {
      AstKind::ArrowFunctionExpression(_) | AstKind::Function(_) => return Some(ancestor_id),
      AstKind::IfStatement(_)
      | AstKind::ConditionalExpression(_)
      | AstKind::LogicalExpression(_) => return None,
      _ => {}
    }
  }
  None
}

#[cfg(test)]
fn build_tracking_scope_ir(
  semantic: &oxc_semantic::Semantic<'_>,
  scope_id: NodeId,
) -> TrackingScopeIR {
  let mut await_ends = Vec::new();
  for (node_id, node) in semantic.nodes().iter_enumerated() {
    if let AstKind::AwaitExpression(await_expression) = node.kind()
      && scope_owns_await(semantic, scope_id, node_id)
    {
      await_ends.push(await_expression.span.end);
    }
  }
  await_ends.sort_unstable();
  TrackingScopeIR { await_ends }
}

#[cfg(test)]
fn scope_owns_await(
  semantic: &oxc_semantic::Semantic<'_>,
  scope_id: NodeId,
  await_id: NodeId,
) -> bool {
  for ancestor_id in semantic.nodes().ancestor_ids(await_id) {
    if ancestor_id == scope_id {
      return true;
    }
    match semantic.nodes().kind(ancestor_id) {
      AstKind::ArrowFunctionExpression(_)
      | AstKind::Function(_)
      | AstKind::IfStatement(_)
      | AstKind::ConditionalExpression(_)
      | AstKind::LogicalExpression(_) => return false,
      _ => {}
    }
  }
  false
}

fn is_after_top_level_await_ir(ir: &TrackingScopeIR, read: &RawReactiveRead) -> bool {
  // Any await that fully precedes the read.
  let index = ir.await_ends.partition_point(|&end| end <= read.span.start);
  index > 0
}

/// Last pause/resume before `pos` in one function. No events keeps `inherit`.
/// Vue's `shouldTrack` is a stack, not a counter — this is still "last event",
/// the same fold as the committed `pause-tracking-window` cases.
fn pause_state_at(events: &[(u32, bool)], pos: u32, inherit: bool) -> bool {
  let mut paused = inherit;
  for (end, is_pause) in events {
    if *end > pos {
      break;
    }
    paused = *is_pause;
  }
  paused
}

fn pause_events_for(
  irs: &BTreeMap<NodeId, Vec<(u32, bool)>>,
  function_id: NodeId,
) -> &[(u32, bool)] {
  irs.get(&function_id).map_or(&[], Vec::as_slice)
}

/// Per-function pause/resume, plus a synthetic event at each same-file helper
/// call end when that callee's last event is pause or resume (leak).
fn build_function_pause_irs(
  semantic: &Semantic<'_>,
  imported_bindings: &BTreeMap<String, (String, String)>,
) -> BTreeMap<NodeId, Vec<(u32, bool)>> {
  let mut raw: BTreeMap<NodeId, Vec<(u32, bool)>> = BTreeMap::new();
  for (_, node) in semantic.nodes().iter_enumerated() {
    let AstKind::CallExpression(call) = node.kind() else {
      continue;
    };
    let is_pause = if is_pause_tracking_call(semantic, call, imported_bindings) {
      true
    } else if is_resume_tracking_call(semantic, call, imported_bindings) {
      false
    } else {
      continue;
    };
    let Some(owner) = innermost_function_id(semantic, call.node_id.get()) else {
      continue;
    };
    raw.entry(owner).or_default().push((call.span.end, is_pause));
  }
  let helper_calls = local_helper_calls_by_owner(semantic);
  let mut owners: BTreeSet<NodeId> = raw.keys().copied().collect();
  owners.extend(helper_calls.keys().copied());
  let mut memo = BTreeMap::new();
  let mut visiting = BTreeSet::new();
  for owner in owners {
    enrich_function_pause_events(owner, &raw, &helper_calls, &mut memo, &mut visiting);
  }
  memo
}

fn enrich_function_pause_events(
  function_id: NodeId,
  raw: &BTreeMap<NodeId, Vec<(u32, bool)>>,
  helper_calls: &BTreeMap<NodeId, Vec<(u32, NodeId)>>,
  memo: &mut BTreeMap<NodeId, Vec<(u32, bool)>>,
  visiting: &mut BTreeSet<NodeId>,
) -> Vec<(u32, bool)> {
  if let Some(events) = memo.get(&function_id) {
    return events.clone();
  }
  if !visiting.insert(function_id) {
    let mut events = raw.get(&function_id).cloned().unwrap_or_default();
    events.sort_by_key(|(end, _)| *end);
    return events;
  }
  let mut events = raw.get(&function_id).cloned().unwrap_or_default();
  if let Some(calls) = helper_calls.get(&function_id) {
    for &(end, callee_id) in calls {
      let nested = enrich_function_pause_events(callee_id, raw, helper_calls, memo, visiting);
      if let Some((_, is_pause)) = nested.last() {
        events.push((end, *is_pause));
      }
    }
  }
  events.sort_by_key(|(end, _)| *end);
  visiting.remove(&function_id);
  memo.insert(function_id, events.clone());
  events
}

fn is_pause_tracking_call(
  semantic: &Semantic<'_>,
  call: &oxc_ast::ast::CallExpression<'_>,
  imported_bindings: &BTreeMap<String, (String, String)>,
) -> bool {
  resolved_vue_callee(semantic, &call.callee, imported_bindings, ScriptKind::Script)
    .is_some_and(|callee| matches!(callee.as_str(), "pauseTracking"))
}

fn is_resume_tracking_call(
  semantic: &Semantic<'_>,
  call: &oxc_ast::ast::CallExpression<'_>,
  imported_bindings: &BTreeMap<String, (String, String)>,
) -> bool {
  resolved_vue_callee(semantic, &call.callee, imported_bindings, ScriptKind::Script)
    .is_some_and(|callee| matches!(callee.as_str(), "enableTracking" | "resetTracking"))
}

pub(super) struct ClassifyRead<'a> {
  semantic: &'a oxc_semantic::Semantic<'a>,
  scope_id: NodeId,
  body: Option<&'a FunctionBody<'a>>,
  raw_reads: &'a [RawReactiveRead],
  read: &'a RawReactiveRead,
  sfc_source: &'a str,
  script_offset: usize,
  ir: &'a TrackingScopeIR,
  pause_irs: &'a BTreeMap<NodeId, Vec<(u32, bool)>>,
}

pub(super) fn classify_scope_reads(
  semantic: &oxc_semantic::Semantic<'_>,
  scope_id: NodeId,
  body: Option<&FunctionBody<'_>>,
  raw_reads: &[RawReactiveRead],
  sfc_source: &str,
  script_offset: usize,
  ir: &ScopeIrIndex,
) -> Vec<ReactiveReadFact> {
  if raw_reads.is_empty() {
    return Vec::new();
  }
  let tracking = ir.tracking_ir(scope_id);
  raw_reads
    .iter()
    .map(|read| {
      classify_read(&ClassifyRead {
        semantic,
        scope_id,
        body,
        raw_reads,
        read,
        sfc_source,
        script_offset,
        ir: &tracking,
        pause_irs: ir.pause_irs(),
      })
    })
    .collect()
}

/// Guards on the read inside its owning function, plus caller guards at each
/// follow hop. A hop with any unguarded (or both-arm-covered) call site adds
/// nothing — that hop does not constrain the read.
fn classify_path_guards(input: &ClassifyRead<'_>) -> PathGuards {
  let local_scope =
    innermost_function_id(input.semantic, input.read.node_id).unwrap_or(input.scope_id);
  let local_body = function_body_of(input.semantic, local_scope).or(input.body);
  let mut guards =
    path_guards(input.semantic, local_scope, local_body, input.raw_reads, input.read);
  for hop in &input.read.caller_hops {
    let site = caller_hop_guards(input.semantic, input.raw_reads, input.read, hop);
    guards.conditional |= site.conditional;
    guards.reactive.extend(site.reactive);
  }
  if !input.read.caller_hops.is_empty() {
    for guard in &mut guards.reactive {
      if let Some(condition) = &mut guard.condition {
        condition.predicate = None;
      }
    }
  }
  guards.reactive.sort_by_key(|guard| (guard.read.span.start, guard.role as u8));
  guards.reactive.dedup_by(|left, right| {
    left.role == right.role
      && left.read.binding == right.read.binding
      && left.read.property == right.read.property
      && left.read.span == right.read.span
  });
  guards
}

fn caller_hop_guards(
  semantic: &Semantic<'_>,
  raw_reads: &[RawReactiveRead],
  read: &RawReactiveRead,
  call_sites: &[NodeId],
) -> PathGuards {
  let Some(first) = call_sites.first().copied() else {
    return PathGuards::default();
  };
  let owner = innermost_function_id(semantic, first).unwrap_or(first);
  let body = function_body_of(semantic, owner);
  let proxies: Vec<RawReactiveRead> = call_sites
    .iter()
    .map(|&call_id| {
      RawReactiveRead::local(
        call_id,
        read.binding.clone(),
        read.property.clone(),
        semantic.nodes().kind(call_id).span(),
        false,
      )
    })
    .collect();
  let mut combined = raw_reads.to_vec();
  combined.extend(proxies.iter().cloned());
  let mut merged = PathGuards { conditional: true, reactive: Vec::new() };
  for proxy in &proxies {
    let site = path_guards(semantic, owner, body, &combined, proxy);
    if !site.conditional {
      return PathGuards::default();
    }
    merged.reactive.extend(site.reactive);
  }
  merged
}

fn hop_all_paused(input: &ClassifyRead<'_>, hop: &[NodeId], inherit: bool) -> bool {
  if hop.is_empty() {
    return inherit;
  }
  hop.iter().all(|&call_id| {
    let owner = innermost_function_id(input.semantic, call_id).unwrap_or(input.scope_id);
    let start = input.semantic.nodes().kind(call_id).span().start;
    pause_state_at(pause_events_for(input.pause_irs, owner), start, inherit)
  })
}

/// Pause on the owning function, caller hops, and (when the read is in-scope
/// rather than followed) the tracking-scope IR so inline HOF callbacks still
/// see `pauseTracking()` in the parent. Followed reads never compare helper
/// spans against caller events.
fn read_is_after_pause(input: &ClassifyRead<'_>) -> bool {
  let owner = innermost_function_id(input.semantic, input.read.node_id).unwrap_or(input.scope_id);
  if input.read.caller_hops.is_empty() {
    let mut paused = pause_state_at(
      pause_events_for(input.pause_irs, input.scope_id),
      input.read.span.start,
      false,
    );
    if owner != input.scope_id {
      paused =
        pause_state_at(pause_events_for(input.pause_irs, owner), input.read.span.start, paused);
    }
    return paused;
  }
  let mut paused = false;
  for hop in input.read.caller_hops.iter().rev() {
    paused = hop_all_paused(input, hop, paused);
  }
  pause_state_at(pause_events_for(input.pause_irs, owner), input.read.span.start, paused)
}

fn classify_read(input: &ClassifyRead<'_>) -> ReactiveReadFact {
  let outside = input.read.outside_tracking || read_is_after_pause(input);
  let guards = if outside { PathGuards::default() } else { classify_path_guards(input) };
  let kind = if outside {
    ReactiveReadKind::OutsideTracking
  } else if is_after_top_level_await_ir(input.ir, input.read) {
    ReactiveReadKind::AfterAwait
  } else if guards.conditional {
    ReactiveReadKind::Conditional
  } else {
    ReactiveReadKind::Unconditional
  };
  let guarded_by = guards.reactive.first().map(|guard| guard.read.binding.clone());
  ReactiveReadFact {
    binding: input.read.binding.clone(),
    property: input.read.property.clone(),
    kind,
    guards: guards
      .reactive
      .into_iter()
      .map(|guard| ReactiveGuardFact {
        binding: guard.read.binding,
        property: guard.read.property,
        span: source_span(input.sfc_source, input.script_offset, guard.read.span),
        role: guard.role,
        condition: guard.condition.map(|condition| {
          Box::new(ReactiveGuardCondition {
            predicate: condition.predicate,
            expected: condition.expected,
            span: source_span(input.sfc_source, input.script_offset, condition.span),
          })
        }),
      })
      .collect(),
    guarded_by,
    span: source_span(input.sfc_source, input.script_offset, input.read.span),
  }
}

#[cfg(test)]
mod scope_ir_equiv {
  use oxc_allocator::Allocator;
  use oxc_ast::AstKind;
  use oxc_parser::Parser;
  use oxc_semantic::SemanticBuilder;
  use oxc_span::SourceType;

  use super::{
    ScopeIrIndex, build_tracking_scope_ir, is_pause_tracking_call, is_resume_tracking_call,
  };
  use crate::trace::follow::innermost_function_id;
  use crate::trace::kinds::collect_imported_bindings;

  #[test]
  fn file_scope_ir_matches_await_walk() {
    let source = "\
import { ref, computed, watchEffect, toValue, pauseTracking, enableTracking } from 'vue';
const x = ref(0);
const items = ref([1]);
async function inner() { await Promise.resolve(); return x.value; }
async function load() { return inner(); }
const c = computed(async () => {
  const before = x.value;
  await Promise.resolve();
  if (before) { await Promise.resolve(); }
  before ? await Promise.resolve() : 0;
  before && await Promise.resolve();
  items.value.map(async () => { await Promise.resolve(); return load(); });
  Promise.resolve().then(async () => { await Promise.resolve(); });
  toValue(async () => { await Promise.resolve(); return x.value; });
  return x.value;
});
function paused() { pauseTracking(); return x.value; }
watchEffect(() => {
  pauseTracking();
  void paused();
  enableTracking();
  void x.value;
});
void c.value;
";
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, SourceType::ts()).parse();
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let built = SemanticBuilder::new().with_build_nodes(true).build(&parsed.program);
    assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);
    let semantic = &built.semantic;
    let imported = collect_imported_bindings(semantic);
    let index = ScopeIrIndex::build(semantic, &imported);

    let mut function_ids = Vec::new();
    for (id, node) in semantic.nodes().iter_enumerated() {
      if matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)) {
        function_ids.push(id);
      }
    }
    assert!(
      function_ids.len() >= 6,
      "expected helpers + computed/HOF/then/toValue arrows, got {}",
      function_ids.len()
    );

    let mut saw_await_owner = false;
    for &scope_id in &function_ids {
      let walked = build_tracking_scope_ir(semantic, scope_id);
      let indexed = index.tracking_ir(scope_id);
      assert_eq!(walked.await_ends, indexed.await_ends, "await ends scope={scope_id:?}");
      if !walked.await_ends.is_empty() {
        saw_await_owner = true;
      }
    }
    assert!(saw_await_owner, "fixture must own at least one top-level await");

    for (_, node) in semantic.nodes().iter_enumerated() {
      let AstKind::CallExpression(call) = node.kind() else {
        continue;
      };
      let is_pause = if is_pause_tracking_call(semantic, call, &imported) {
        true
      } else if is_resume_tracking_call(semantic, call, &imported) {
        false
      } else {
        continue;
      };
      let Some(owner) = innermost_function_id(semantic, call.node_id.get()) else {
        continue;
      };
      assert!(
        index
          .pause_irs()
          .get(&owner)
          .is_some_and(|events| events.contains(&(call.span.end, is_pause))),
        "pause/resume at {} missing from owner={owner:?}",
        call.span.end
      );
    }
  }
}
