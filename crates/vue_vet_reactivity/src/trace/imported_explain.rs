//! Compare-only projection of one direct named local import.
use oxc_ast::{
  AstKind,
  ast::{
    Argument, Declaration, Expression, ImportDeclarationSpecifier, ImportOrExportKind, Statement,
  },
};
use oxc_semantic::Semantic;
use oxc_span::GetSpan;
use vue_vet_core::{ReactivityGraph, ScopeExplain, SourceSpan};

use super::{
  ModuleSource,
  branch_explain::{conditions_in, has_branch, operand},
  kinds::{module_export_name, source_span, span_contains},
  scopes::explain_helper_body,
  summary::visit_module_semantic,
};

pub struct ScopedImportCall {
  pub local: String,
  pub exported: String,
  pub specifier: String,
  pub span: SourceSpan,
}

pub struct ScopedHelper {
  pub call: ScopedImportCall,
  pub scope: ScopeExplain,
  pub conditions: Vec<(usize, String)>,
}

#[derive(Default)]
pub struct ScopedEvidence {
  pub conditions: Vec<(usize, String)>,
  pub import: Option<ScopedImportCall>,
}

/// Compare-only evidence from a single parse of the selected caller.
#[must_use]
#[cold]
pub fn scoped_evidence(module: &ModuleSource, scope: &ScopeExplain) -> ScopedEvidence {
  let inspect_branch = scope.tracks.iter().any(has_branch);
  let inspect_import = scope.kind == "computed" && scope.unknown_calls.len() == 1;
  let mut result = ScopedEvidence::default();
  if (inspect_branch || inspect_import)
    && visit_module_semantic(module, &mut |semantic| {
      if inspect_branch {
        conditions_in(semantic, module.source_offset, scope, &mut result.conditions);
      }
      if inspect_import {
        result.import = import_call(semantic, module, scope);
      }
    })
    .is_err()
  {
    return ScopedEvidence::default();
  }
  result
}

fn import_call(
  semantic: &Semantic<'_>,
  module: &ModuleSource,
  scope: &ScopeExplain,
) -> Option<ScopedImportCall> {
  let base = module.source_offset;
  let outer = semantic.nodes().into_iter().find_map(|node| {
    let AstKind::CallExpression(call) = node.kind() else { return None };
    (base + call.span.start as usize == scope.span.offset
      && call.span.size() as usize == scope.span.length)
      .then_some(call)
  })?;
  let [Argument::ArrowFunctionExpression(callback)] = outer.arguments.as_slice() else {
    return None;
  };
  if callback.r#async || !callback.params.items.is_empty() || callback.params.rest.is_some() {
    return None;
  }
  let [statement] = callback.body.statements.as_slice() else { return None };
  let expression = match statement {
    Statement::ExpressionStatement(stmt) if callback.expression => &stmt.expression,
    Statement::ReturnStatement(stmt) => stmt.argument.as_ref()?,
    _ => return None,
  };
  let Expression::CallExpression(call) = operand(expression) else { return None };
  if call.optional || !call.arguments.is_empty() {
    return None;
  }
  let callee = call.callee.get_identifier_reference()?;
  if scope.unknown_calls.first()?.as_str() != callee.name.as_str() {
    return None;
  }
  let symbol = semantic.scoping().get_reference(callee.reference_id.get()?).symbol_id()?;
  for statement in &semantic.nodes().program().body {
    let Statement::ImportDeclaration(decl) = statement else { continue };
    let specifier = decl.source.value.as_str();
    if decl.import_kind == ImportOrExportKind::Type
      || !(specifier.starts_with("./") || specifier.starts_with("../"))
    {
      continue;
    }
    let Some(bindings) = &decl.specifiers else { continue };
    for binding in bindings {
      let ImportDeclarationSpecifier::ImportSpecifier(binding) = binding else { continue };
      if binding.local.symbol_id.get() == Some(symbol)
        && binding.import_kind != ImportOrExportKind::Type
      {
        return Some(ScopedImportCall {
          local: callee.name.to_string(),
          exported: module_export_name(&binding.imported),
          specifier: specifier.to_owned(),
          span: source_span(module.span_origin(), base, call.span),
        });
      }
    }
  }
  None
}

/// Trace a named, synchronous, zero-argument function declared by this module.
/// Re-exports, mutable definitions, and wrapper calls are outside this model.
#[must_use]
#[cold]
pub fn explain_scoped_helper(
  module: &ModuleSource,
  graph: &ReactivityGraph,
  call: ScopedImportCall,
) -> Option<ScopedHelper> {
  let mut result = None;
  visit_module_semantic(module, &mut |semantic| {
    result = helper_in(semantic, module, graph, &call.exported);
  })
  .ok()?;
  let (scope, conditions) = result?;
  Some(ScopedHelper { call, scope, conditions })
}

fn helper_in(
  semantic: &Semantic<'_>,
  module: &ModuleSource,
  graph: &ReactivityGraph,
  export: &str,
) -> Option<(ScopeExplain, Vec<(usize, String)>)> {
  let mut declarations = semantic.nodes().program().body.iter().filter_map(|statement| {
    let Statement::ExportNamedDeclaration(decl) = statement else { return None };
    let Some(Declaration::FunctionDeclaration(function)) = decl.declaration.as_ref() else {
      return None;
    };
    (function.id.as_ref()?.name == export).then_some(function.as_ref())
  });
  let function = declarations.next()?;
  if declarations.next().is_some()
    || function.r#async
    || function.generator
    || !function.params.items.is_empty()
    || function.params.rest.is_some()
    || semantic.scoping().symbol_is_mutated(function.id.as_ref()?.symbol_id.get()?)
  {
    return None;
  }
  if semantic.nodes().into_iter().any(|node| {
    let kind = node.kind();
    matches!(
      kind,
      AstKind::CallExpression(_) | AstKind::NewExpression(_) | AstKind::ArrowFunctionExpression(_)
    ) && span_contains(function.span, kind.span())
  }) {
    return None;
  }
  let fact = explain_helper_body(semantic, module, &graph.bindings, function, export)?;
  let scope = crate::explain_tracking_scope(module.id.as_str(), &fact);
  if !scope.analysis_complete || !fact.writes.is_empty() || !scope.does_not_track.is_empty() {
    return None;
  }
  let mut conditions = Vec::new();
  conditions_in(semantic, module.source_offset, &scope, &mut conditions);
  Some((scope, conditions))
}
