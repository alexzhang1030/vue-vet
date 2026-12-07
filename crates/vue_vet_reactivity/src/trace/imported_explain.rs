//! Compare-only projection of one direct named local import.
use oxc_ast::{
  AstKind,
  ast::{
    Argument, BindingPattern, Declaration, Expression, IdentifierReference,
    ImportDeclarationSpecifier, ImportOrExportKind, ModuleExportName, ObjectPropertyKind,
    PropertyKey, Statement, UnaryOperator,
  },
};
use oxc_semantic::{Semantic, SymbolId};
use oxc_span::GetSpan;
use vue_vet_core::{
  ReactiveBindingFact, ReactiveBindingKind, ReactivityGraph, ScopeExplain, SourceSpan,
};

use super::{
  ModuleSource,
  branch_explain::{conditions_in, has_branch, operand},
  kinds::{module_export_name, reference_resolves_to_binding, source_span, span_contains},
  scopes::explain_helper_body,
  summary::visit_module_semantic,
};

pub struct ScopedImportCall {
  pub local: String,
  pub exported: String,
  pub specifier: String,
  pub span: SourceSpan,
  pub argument: Option<Box<ScopedArgument>>,
}

pub struct ScopedArgument {
  pub binding: String,
  pub declaration: SourceSpan,
  pub usage: SourceSpan,
  fields: Vec<String>,
}

pub struct ScopedParameter {
  pub name: String,
  pub span: SourceSpan,
}

pub struct ScopedHelper {
  pub call: ScopedImportCall,
  pub scope: ScopeExplain,
  pub conditions: Vec<(usize, String)>,
  pub parameter: Option<ScopedParameter>,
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
  scoped_evidence_with_bindings(module, scope, &[])
}

/// Use the caller module's linked binding facts for a bounded named argument.
#[must_use]
#[cold]
pub fn scoped_evidence_with_bindings(
  module: &ModuleSource,
  scope: &ScopeExplain,
  bindings: &[ReactiveBindingFact],
) -> ScopedEvidence {
  let inspect_branch = scope.tracks.iter().any(has_branch);
  let inspect_import = scope.kind == "computed" && scope.unknown_calls.len() == 1;
  let mut result = ScopedEvidence::default();
  if (inspect_branch || inspect_import)
    && visit_module_semantic(module, &mut |semantic| {
      if inspect_branch {
        conditions_in(semantic, module.source_offset, scope, &mut result.conditions);
      }
      if inspect_import {
        result.import = import_call(semantic, module, scope, bindings);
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
  bindings: &[ReactiveBindingFact],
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
  if call.optional {
    return None;
  }
  let callee = call.callee.get_identifier_reference()?;
  if scope.unknown_calls.first()?.as_str() != callee.name.as_str() {
    return None;
  }
  let (specifier, imported) = named_import(semantic, callee)?;
  if !(specifier.starts_with("./") || specifier.starts_with("../")) {
    return None;
  }
  let argument = match call.arguments.as_slice() {
    [] => None,
    [Argument::Identifier(identifier)] => {
      Some(Box::new(stable_argument(semantic, module, identifier, bindings)?))
    }
    _ => return None,
  };
  Some(ScopedImportCall {
    local: callee.name.to_string(),
    exported: module_export_name(imported),
    specifier: specifier.to_owned(),
    span: source_span(module.span_origin(), base, call.span),
    argument,
  })
}

#[inline(never)]
fn named_import<'a>(
  semantic: &Semantic<'a>,
  reference: &IdentifierReference<'_>,
) -> Option<(&'a str, &'a ModuleExportName<'a>)> {
  let symbol = symbol_of(semantic, reference)?;
  for statement in &semantic.nodes().program().body {
    let Statement::ImportDeclaration(decl) = statement else { continue };
    if decl.import_kind == ImportOrExportKind::Type {
      continue;
    }
    let Some(bindings) = &decl.specifiers else { continue };
    for binding in bindings {
      let ImportDeclarationSpecifier::ImportSpecifier(binding) = binding else { continue };
      if binding.local.symbol_id.get() == Some(symbol)
        && binding.import_kind != ImportOrExportKind::Type
      {
        return Some((decl.source.value.as_str(), &binding.imported));
      }
    }
  }
  None
}

fn symbol_of(semantic: &Semantic<'_>, reference: &IdentifierReference<'_>) -> Option<SymbolId> {
  semantic.scoping().get_reference(reference.reference_id.get()?).symbol_id()
}

#[cold]
fn stable_argument(
  semantic: &Semantic<'_>,
  module: &ModuleSource,
  identifier: &IdentifierReference<'_>,
  bindings: &[ReactiveBindingFact],
) -> Option<ScopedArgument> {
  let symbol = symbol_of(semantic, identifier)?;
  // Single use blocks reassignment, member writes, aliases and escapes alike.
  if semantic.scoping().root_scope_flags().contains_direct_eval()
    || semantic.scoping().get_resolved_reference_ids(symbol).len() != 1
  {
    return None;
  }
  let linked = bindings.iter().find(|binding| {
    binding.name == identifier.name.as_str()
      && binding.kind == ReactiveBindingKind::Reactive
      && binding.alias_of.is_none()
      && reference_resolves_to_binding(semantic, identifier, binding, module.source_offset)
  })?;
  let declaration = semantic.nodes().program().body.iter().find_map(|statement| {
    let Statement::VariableDeclaration(decl) = statement else { return None };
    if !decl.kind.is_const() {
      return None;
    }
    decl.declarations.iter().find(|declarator| {
      matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.symbol_id.get() == Some(symbol))
    })
  })?;
  if declaration.type_annotation.is_some() {
    return None;
  }
  let Expression::CallExpression(factory) = declaration.init.as_ref()? else { return None };
  if factory.optional || factory.type_arguments.is_some() {
    return None;
  }
  let (specifier, export) = named_import(semantic, factory.callee.get_identifier_reference()?)?;
  if specifier != "vue" || export.name().as_str() != "reactive" {
    return None;
  }
  let [Argument::ObjectExpression(record)] = factory.arguments.as_slice() else { return None };
  if record.properties.len() > 16 {
    return None;
  }
  let mut fields = Vec::new();
  for entry in &record.properties {
    let ObjectPropertyKind::ObjectProperty(property) = entry else { return None };
    let PropertyKey::StaticIdentifier(key) = &property.key else { return None };
    let key = key.name.as_str();
    // Vue handles these keys specially; they are not ordinary tracked
    // primitive fields and __v_skip can bypass proxy creation entirely.
    if property.computed
      || key.starts_with("__v_")
      || matches!(key, "__proto__" | "__isVue" | "hasOwnProperty")
      || !matches!(
        property.value,
        Expression::NumericLiteral(_)
          | Expression::StringLiteral(_)
          | Expression::BooleanLiteral(_)
          | Expression::NullLiteral(_)
      )
    {
      return None;
    }
    fields.push(key.to_owned());
  }
  Some(ScopedArgument {
    binding: linked.name.clone(),
    declaration: source_span(
      module.span_origin(),
      module.source_offset,
      semantic.scoping().symbol_span(symbol),
    ),
    usage: source_span(module.span_origin(), module.source_offset, identifier.span),
    fields,
  })
}

/// Trace a named, synchronous function declared by this module.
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
    result = helper_in(semantic, module, graph, &call);
  })
  .ok()?;
  let (scope, conditions, parameter) = result?;
  Some(ScopedHelper { call, scope, conditions, parameter })
}

type HelperProjection = (ScopeExplain, Vec<(usize, String)>, Option<ScopedParameter>);

fn helper_in(
  semantic: &Semantic<'_>,
  module: &ModuleSource,
  graph: &ReactivityGraph,
  call: &ScopedImportCall,
) -> Option<HelperProjection> {
  let export = &call.exported;
  let mut declarations = semantic.nodes().program().body.iter().filter_map(|statement| {
    let Statement::ExportNamedDeclaration(decl) = statement else { return None };
    let Some(Declaration::FunctionDeclaration(function)) = decl.declaration.as_ref() else {
      return None;
    };
    (function.id.as_ref()?.name.as_str() == export).then_some(function.as_ref())
  });
  let function = declarations.next()?;
  if declarations.next().is_some()
    || function.r#async
    || function.generator
    || function.params.rest.is_some()
    || semantic.scoping().symbol_is_mutated(function.id.as_ref()?.symbol_id.get()?)
  {
    return None;
  }
  let mut parameter = None;
  let mut parameter_id = None;
  let bindings = match (call.argument.as_deref(), function.params.items.as_slice()) {
    (None, []) => graph.bindings.as_slice(),
    (Some(_), [param]) => {
      let BindingPattern::BindingIdentifier(id) = &param.pattern else { return None };
      if param.initializer.is_some()
        || param.optional
        || param.type_annotation.is_some()
        || !param.decorators.is_empty()
        || function.type_parameters.is_some()
        || function.this_param.is_some()
      {
        return None;
      }
      parameter_id = Some(id.symbol_id.get()?);
      let span = source_span(module.span_origin(), module.source_offset, id.span);
      parameter = Some(ReactiveBindingFact::plain(
        id.name.to_string(),
        ReactiveBindingKind::Reactive,
        false,
        span,
      ));
      std::slice::from_ref(parameter.as_ref()?)
    }
    _ => return None,
  };
  for node in semantic.nodes() {
    let kind = node.kind();
    if !span_contains(function.span, kind.span()) {
      continue;
    }
    if matches!(
      kind,
      AstKind::CallExpression(_) | AstKind::NewExpression(_) | AstKind::ArrowFunctionExpression(_)
    ) {
      return None;
    }
    if let (Some(argument), Some(parameter_id)) = (call.argument.as_deref(), parameter_id) {
      match kind {
        AstKind::AssignmentExpression(_)
        | AstKind::UpdateExpression(_)
        | AstKind::TaggedTemplateExpression(_)
        | AstKind::SpreadElement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForInStatement(_) => return None,
        AstKind::Function(nested) if nested.span != function.span => return None,
        AstKind::UnaryExpression(expr) if expr.operator == UnaryOperator::Delete => return None,
        AstKind::IdentifierReference(reference) => {
          let symbol = symbol_of(semantic, reference)?;
          if symbol == parameter_id {
            let AstKind::StaticMemberExpression(member) = semantic.nodes().parent_kind(node.id())
            else {
              return None;
            };
            if member.optional
              || !argument.fields.iter().any(|field| field == member.property.name.as_str())
            {
              return None;
            }
          } else if !span_contains(function.span, semantic.scoping().symbol_span(symbol)) {
            return None;
          }
        }
        _ => {}
      }
    }
  }
  let mut fact = explain_helper_body(semantic, module, bindings, function, export)?;
  let parameter =
    parameter.map(|parameter| ScopedParameter { name: parameter.name, span: parameter.span });
  if let Some(argument) = call.argument.as_deref() {
    // This tracer was seeded with exactly one binding. Canonicalize its guard
    // and read names before projecting normalized predicates from their spans.
    for read in &mut fact.reads {
      read.binding.clone_from(&argument.binding);
      for guard in &mut read.guards {
        guard.binding.clone_from(&argument.binding);
      }
    }
  }
  let scope = crate::explain_tracking_scope(module.id.as_str(), &fact);
  if !scope.analysis_complete || !fact.writes.is_empty() || !scope.does_not_track.is_empty() {
    return None;
  }
  let mut conditions = Vec::new();
  conditions_in(semantic, module.source_offset, &scope, &mut conditions);
  Some((scope, conditions, parameter))
}
